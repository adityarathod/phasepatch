#[cfg(not(target_os = "macos"))]
compile_error!("Phasepatch supports macOS only.");

mod analysis;
mod beatkeeper;
mod config;
mod engine;
mod log;
mod memory;
mod offsets;
mod outputmodules;
mod ui;
mod utils;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    actions, div, px, size, App, AppContext, Bounds, Context, FontWeight, Menu, MenuItem, QuitMode,
    Render, SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions,
};

use beatkeeper::BeatKeeper;
use config::Config;
use engine::{cmp_versions, VERSION};
use log::{Logger, ScopedLogger};
use offsets::RekordboxOffsets;
use outputmodules::all_module_definitions;
use ui::RkbxApp;

actions!(phasepatch, [AboutPhasepatch, QuitPhasepatch]);

struct AboutView;

impl Render for AboutView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        use crate::ui::theme::*;
        div()
            .size_full()
            .bg(BG_APP)
            .text_color(TEXT_PRIMARY)
            .font_family(FONT_SANS)
            .flex()
            .flex_col()
            .justify_center()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .text_size(px(28.))
                    .font_weight(FontWeight::MEDIUM)
                    .child("Phasepatch"),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(TEXT_SECONDARY)
                    .child(format!("Version {VERSION}")),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .child("Performance monitor and signal routing for Rekordbox"),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(TEXT_SECONDARY)
                    .child("Modified from rkbx_link by grufkork and contributors"),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(TEXT_SECONDARY)
                    .child("GNU General Public License v3 · provided without warranty"),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.))
                    .child(
                        action_button("about-upstream", "Upstream rkbx_link", false).on_click(
                            |_, _, cx| cx.open_url("https://github.com/grufkork/rkbx_link"),
                        ),
                    )
                    .child(
                        action_button("about-source", "Phasepatch source & license", false)
                            .on_click(|_, _, cx| {
                                cx.open_url("https://github.com/adityarathod/phasepatch")
                            }),
                    ),
            )
    }
}

fn install_app_menu(cx: &mut App) {
    cx.on_action(|_: &QuitPhasepatch, cx| cx.quit());
    cx.on_action(|_: &AboutPhasepatch, cx| {
        let bounds = Bounds::centered(None, size(px(460.), px(260.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("About Phasepatch".into()),
                    ..Default::default()
                }),
                is_resizable: false,
                is_minimizable: false,
                ..Default::default()
            },
            |_, cx| cx.new(|_| AboutView),
        )
        .detach();
    });
    cx.set_menus([Menu::new("Phasepatch").items([
        MenuItem::action("About Phasepatch", AboutPhasepatch),
        MenuItem::separator(),
        MenuItem::action("Quit Phasepatch", QuitPhasepatch),
    ])]);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(index) = args.iter().position(|arg| arg == "--fixture") {
        let paths = args[index + 1..]
            .iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>();
        if paths.is_empty() || paths.len() > 4 {
            eprintln!(
                "Usage: rkbx_link --fixture <ANLZ.DAT|--empty|--unsupported> [up to four slots]"
            );
            return;
        }
        run_gui(Some(paths));
    } else if args.iter().any(|arg| arg == "--headless" || arg == "--cli") {
        run_headless();
    } else {
        run_gui(None);
    }
}

fn bundle_resources_dir(exe_path: &Path) -> Option<PathBuf> {
    let macos_dir = exe_path.parent()?;
    if macos_dir.file_name()?.to_str()? != "MacOS" {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name()?.to_str()? != "Contents" {
        return None;
    }
    Some(contents_dir.join("Resources"))
}

fn seed_file_if_missing(src: &Path, dst: &Path, logger: &Arc<Logger>) {
    if dst.exists() || !src.exists() {
        return;
    }
    let result = (|| -> io::Result<()> {
        let directory = dst.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "No destination directory")
        })?;
        fs::create_dir_all(directory)?;
        let staged = directory.join(format!(
            ".phasepatch-seed-{}-{}",
            std::process::id(),
            dst.file_name().unwrap_or_default().to_string_lossy()
        ));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged)?;
        let result = (|| -> io::Result<()> {
            io::copy(&mut fs::File::open(src)?, &mut file)?;
            file.sync_all()?;
            drop(file);
            // Link the complete file only if the destination still does not exist.
            match fs::hard_link(&staged, dst) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
                result => result,
            }
        })();
        let _ = fs::remove_file(staged);
        result
    })();
    match result {
        Ok(()) => logger.info("App", &format!("Seeded {} from app bundle", dst.display())),
        Err(e) => logger.warning("App", &format!("Failed to seed {}: {e}", dst.display())),
    }
}

fn prepare_working_directory(logger: &Arc<Logger>) {
    let Some(resources_dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| bundle_resources_dir(&exe))
    else {
        return;
    };

    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };

    let app_dir = home
        .join("Library")
        .join("Application Support")
        .join("rkbx_link");

    if let Err(e) = fs::create_dir_all(&app_dir) {
        logger.error(
            "App",
            &format!(
                "Failed to create app data directory {}: {e}",
                app_dir.display()
            ),
        );
        return;
    }

    seed_file_if_missing(
        &resources_dir.join("config"),
        &app_dir.join("config"),
        logger,
    );

    if let Err(e) = std::env::set_current_dir(&app_dir) {
        logger.error(
            "App",
            &format!(
                "Failed to switch working directory to {}: {e}",
                app_dir.display()
            ),
        );
    } else {
        logger.info(
            "App",
            &format!("Using app data directory: {}", app_dir.display()),
        );
    }
}

fn run_gui(fixture_paths: Option<Vec<PathBuf>>) {
    let logger = Arc::new(Logger::new(true));
    if fixture_paths.is_none() {
        prepare_working_directory(&logger);
    }
    let mut config = if fixture_paths.is_none() {
        Config::read(ScopedLogger::new(&logger, "Config"))
    } else {
        Config::from_map(Default::default(), ScopedLogger::new(&logger, "Config"))
    };
    let debug_enabled = config.get_or_default_silent("app.debug", true);
    logger.set_debug_enabled(debug_enabled);
    config.logger = ScopedLogger::new(&logger, "Config");

    gpui_platform::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            install_app_menu(cx);
            let window_size = size(px(940.0), px(660.0));
            let bounds = Bounds::centered(None, window_size, cx);

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(740.0), px(520.0))),
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from(format!("Phasepatch v{VERSION}"))),
                    appears_transparent: false,
                    ..Default::default()
                }),
                focus: true,
                show: true,
                is_movable: true,
                is_resizable: true,
                is_minimizable: true,
                ..Default::default()
            };

            if let Some(paths) = fixture_paths {
                cx.open_window(options, move |_window, cx| {
                    cx.new(|cx| ui::FixtureMonitor::new(paths, cx))
                })
                .detach();
            } else {
                cx.open_window(options, move |_window, cx| {
                    cx.new(|cx| RkbxApp::new(config, logger, cx))
                })
                .detach();
            }

            cx.activate(true);
        });
}

fn run_headless() {
    println!();
    println!("======================================================================");
    println!("Phasepatch v{VERSION} (rkbx_link headless mode)");
    println!("======================================================================");
    println!();

    let logger = Arc::new(Logger::new_cli(true));
    prepare_working_directory(&logger);

    let mut config = Config::read(ScopedLogger::new(&logger, "Config"));
    let debug_enabled = config.get_or_default("app.debug", true);
    logger.set_debug_enabled(debug_enabled);
    config.logger = ScopedLogger::new(&logger, "Config");
    let applogger = ScopedLogger::new(&logger, "App");

    let offsets = match RekordboxOffsets::built_in(ScopedLogger::new(&logger, "Offsets")) {
        Ok(offsets) => offsets,
        Err(e) => {
            applogger.err(&format!("Failed to load built-in offsets: {e}"));
            return;
        }
    };

    let mut versions: Vec<&String> = offsets.keys().collect();
    versions.sort_by(|a, b| cmp_versions(b, a));

    let target_version = if let Some(version) = config.get::<String>("keeper.rekordbox_version") {
        version
    } else if let Some(latest) = versions.first() {
        applogger.info(&format!("Defaulting to version {latest}"));
        (*latest).clone()
    } else {
        applogger.err("Built-in offsets contain no versions");
        return;
    };

    let Some(offset) = offsets.get(&target_version) else {
        applogger.err(&format!(
            "No built-in profile for Rekordbox {target_version}"
        ));
        return;
    };

    applogger.info(&format!("Targeting Rekordbox version {target_version}"));
    BeatKeeper::start(
        offset.clone(),
        all_module_definitions(),
        config,
        ScopedLogger::new(&logger, "BeatKeeper"),
    );
}

#[cfg(test)]
mod main_tests {
    use super::bundle_resources_dir;
    use std::path::{Path, PathBuf};

    #[test]
    fn bundle_seeding_is_idempotent_and_preserves_operator_files() {
        use super::*;
        let directory =
            std::env::temp_dir().join(format!("phasepatch-seed-test-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let source = directory.join("default-config");
        let target = directory.join("user/config");
        fs::write(&source, "keeper.decks 2\n").unwrap();
        let logger = Arc::new(Logger::new(false));
        seed_file_if_missing(&source, &target, &logger);
        assert_eq!(fs::read_to_string(&target).unwrap(), "keeper.decks 2\n");
        fs::write(&target, "keeper.decks 3\n").unwrap();
        seed_file_if_missing(&source, &target, &logger);
        assert_eq!(fs::read_to_string(&target).unwrap(), "keeper.decks 3\n");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn bundle_resources_dir_detects_macos_app_bundle() {
        let exe = Path::new("/Applications/rkbx_link.app/Contents/MacOS/rkbx_link");
        assert_eq!(
            bundle_resources_dir(exe),
            Some(PathBuf::from(
                "/Applications/rkbx_link.app/Contents/Resources"
            ))
        );

        let dev_exe = Path::new("/tmp/phasepatch/target/debug/rkbx_link");
        assert_eq!(bundle_resources_dir(dev_exe), None);
    }
}
