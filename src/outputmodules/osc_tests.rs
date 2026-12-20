use super::*;
use crate::log::Logger;
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::rc::Rc;
use std::time::{Duration, Instant};

fn fixture(interval: Option<Duration>) -> (Osc, UdpSocket, Instant) {
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    sender.connect(receiver.local_addr().unwrap()).unwrap();
    let now = Instant::now();
    let osc = Osc {
        socket: sender,
        info_sent: false,
        logger: ScopedLogger::new(&Rc::new(Logger::new(false)), "osc metadata test"),
        message_toggles: MessageToggles {
            beat_subdivs: vec![],
            beat_master_subdivs: vec![],
            beat_triggers: vec![],
            beat_master_triggers: vec![],
            beat_trigger_autorelease: false,
            time: false,
            time_master: false,
            phrase: false,
            phrase_master: false,
            phrase_output_format: OutputFormat::String,
        },
        // Metadata must not inherit the high-frequency transport throttle.
        send_period: 100,
        send_period_counter: 17,
        last_beat_master: 0.0,
        last_beats: vec![0.0; 4],
        metadata_interval: interval,
        last_metadata_sent: now,
        deck_metadata: std::array::from_fn(|_| None),
        master_metadata: None,
    };
    (osc, receiver, now)
}

fn track(title: &str) -> TrackInfo {
    TrackInfo {
        title: title.into(),
        artist: "artist".into(),
        album: "album".into(),
    }
}

fn expected_metadata(prefix: &str, track: &TrackInfo) -> BTreeMap<String, String> {
    [
        (format!("{prefix}/track/title"), track.title.clone()),
        (format!("{prefix}/track/artist"), track.artist.clone()),
        (format!("{prefix}/track/album"), track.album.clone()),
    ]
    .into_iter()
    .collect()
}

fn receive(receiver: &UdpSocket, count: usize) -> BTreeMap<String, String> {
    let mut messages = BTreeMap::new();
    for _ in 0..count {
        let mut bytes = [0; 2048];
        let size = receiver
            .recv(&mut bytes)
            .expect("expected metadata datagram");
        let (remaining, packet) = rosc::decoder::decode_udp(&bytes[..size]).unwrap();
        assert!(remaining.is_empty());
        let OscPacket::Message(message) = packet else {
            panic!("expected OSC message");
        };
        let [rosc::OscType::String(value)] = message.args.as_slice() else {
            panic!("metadata must contain exactly one string argument");
        };
        assert!(
            messages.insert(message.addr, value.clone()).is_none(),
            "duplicate address in metadata sweep"
        );
    }
    assert_quiet(receiver);
    messages
}

fn assert_quiet(receiver: &UdpSocket) {
    receiver.set_nonblocking(true).unwrap();
    let result = receiver.recv(&mut [0; 2048]);
    receiver.set_nonblocking(false).unwrap();
    assert!(
        matches!(result, Err(error) if error.kind() == ErrorKind::WouldBlock),
        "unexpected extra metadata datagram"
    );
}

#[test]
fn metadata_changes_send_immediately_and_repeat_only_at_the_deadline() {
    let (mut osc, receiver, start) = fixture(Some(Duration::from_secs(1)));
    let current = track("first track");
    osc.track_changed(&current, 0);
    osc.track_changed_master(&current);
    let mut expected = expected_metadata("/0", &current);
    expected.extend(expected_metadata("/master", &current));
    assert_eq!(receive(&receiver, 6), expected);

    osc.send_metadata_if_due(start + Duration::from_millis(999));
    assert_quiet(&receiver);
    osc.send_metadata_if_due(start + Duration::from_secs(1));
    assert_eq!(receive(&receiver, 6), expected);
    osc.send_metadata_if_due(start + Duration::from_secs(1));
    assert_quiet(&receiver);

    // A delayed update sends one current snapshot, not a backlog of missed ticks.
    osc.send_metadata_if_due(start + Duration::from_secs(10));
    assert_eq!(receive(&receiver, 6), expected);
    osc.send_metadata_if_due(start + Duration::from_millis(10_999));
    assert_quiet(&receiver);
}

#[test]
fn repeats_use_latest_metadata_and_preserve_empty_deck_clears() {
    let (mut osc, receiver, start) = fixture(Some(Duration::from_secs(1)));
    let old = track("old track");
    let replacement = track("replacement");
    let empty = TrackInfo::default();
    osc.track_changed(&old, 1);
    assert_eq!(receive(&receiver, 3), expected_metadata("/1", &old));
    osc.track_changed_master(&old);
    assert_eq!(receive(&receiver, 3), expected_metadata("/master", &old));
    osc.track_changed(&replacement, 1);
    assert_eq!(receive(&receiver, 3), expected_metadata("/1", &replacement));
    osc.track_changed_master(&replacement);
    assert_eq!(
        receive(&receiver, 3),
        expected_metadata("/master", &replacement)
    );

    osc.send_metadata_if_due(start + Duration::from_secs(1));
    let mut expected = expected_metadata("/1", &replacement);
    expected.extend(expected_metadata("/master", &replacement));
    assert_eq!(receive(&receiver, 6), expected);

    osc.track_changed(&empty, 1);
    assert_eq!(receive(&receiver, 3), expected_metadata("/1", &empty));
    osc.track_changed_master(&empty);
    assert_eq!(receive(&receiver, 3), expected_metadata("/master", &empty));
    osc.send_metadata_if_due(start + Duration::from_secs(2));
    let mut expected = expected_metadata("/1", &empty);
    expected.extend(expected_metadata("/master", &empty));
    assert_eq!(receive(&receiver, 6), expected);
}

#[test]
fn disabled_repeats_still_send_changes_immediately() {
    let (mut osc, receiver, start) = fixture(None);
    let current = track("event only");
    osc.track_changed(&current, 2);
    assert_eq!(receive(&receiver, 3), expected_metadata("/2", &current));
    osc.track_changed_master(&current);
    assert_eq!(
        receive(&receiver, 3),
        expected_metadata("/master", &current)
    );
    osc.send_metadata_if_due(start + Duration::from_secs(3600));
    assert_quiet(&receiver);
}

#[test]
fn update_hook_repeats_without_playback_events_or_transport_tick() {
    let (mut osc, receiver, start) = fixture(Some(Duration::from_secs(1)));
    let current = track("paused track");
    osc.track_changed_master(&current);
    assert_eq!(
        receive(&receiver, 3),
        expected_metadata("/master", &current)
    );
    osc.last_metadata_sent = start - Duration::from_secs(2);
    osc.pre_update();
    assert_ne!(osc.send_period_counter, 0);
    assert_eq!(
        receive(&receiver, 3),
        expected_metadata("/master", &current)
    );
    osc.pre_update();
    assert_quiet(&receiver);
}

#[test]
fn metadata_interval_accepts_zero_and_fractions_but_rejects_invalid_durations() {
    assert_eq!(parse_metadata_interval(0.0), Ok(None));
    assert_eq!(
        parse_metadata_interval(0.25),
        Ok(Some(Duration::from_millis(250)))
    );
    assert_eq!(
        parse_metadata_interval(1.0),
        Ok(Some(Duration::from_secs(1)))
    );
    for value in [
        -1.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::MAX,
        f64::MIN_POSITIVE,
    ] {
        assert!(
            parse_metadata_interval(value).is_err(),
            "accepted invalid interval {value}"
        );
    }
}
