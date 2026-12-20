use super::*;
use crate::log::Logger;
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn fixture(interval: Option<Duration>) -> (Osc, UdpSocket, Instant) {
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    sender.connect(receiver.local_addr().unwrap()).unwrap();
    let now = Instant::now();
    let source_addr = sender.local_addr().unwrap().to_string();
    let dest_addr = receiver.local_addr().unwrap().to_string();
    let osc = Osc {
        health: Default::default(),
        socket: sender,
        source_addr,
        dest_addr,
        info_sent: false,
        logger: ScopedLogger::new(&Arc::new(Logger::new(false)), "osc metadata test"),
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

fn receive_message(receiver: &UdpSocket, addr: &str, argument: rosc::OscType) {
    let mut bytes = [0; 2048];
    let size = receiver.recv(&mut bytes).unwrap();
    let (_, packet) = rosc::decoder::decode_udp(&bytes[..size]).unwrap();
    assert_eq!(
        packet,
        OscPacket::Message(OscMessage {
            addr: addr.into(),
            args: vec![argument],
        })
    );
}

#[test]
fn transport_addresses_types_subdivisions_and_autorelease() {
    use rosc::OscType::{Float, Int, String};
    let (mut osc, receiver, _) = fixture(None);
    osc.message_toggles.time_master = true;
    osc.message_toggles.time = true;
    osc.message_toggles.phrase_master = true;
    osc.message_toggles.phrase = true;
    osc.message_toggles.beat_master_subdivs = vec![1.];
    osc.message_toggles.beat_master_triggers = vec![1.];
    osc.message_toggles.beat_subdivs = vec![4.];
    osc.message_toggles.beat_trigger_autorelease = true;
    osc.send_period_counter = 0;
    osc.bpm_changed_master(126.5);
    receive_message(&receiver, "/master/bpm/current", Float(126.5));
    osc.original_bpm_changed(120., 0);
    receive_message(&receiver, "/0/bpm/original", Float(120.));
    osc.time_update_master(18.45);
    receive_message(&receiver, "/master/time", Float(18.45));
    osc.time_update(3., 2);
    receive_message(&receiver, "/2/time", Float(3.));
    osc.beat_update(1., 2);
    receive_message(&receiver, "/2/beat/subdiv/4", Float(0.25));
    osc.beat_update_master(0.75);
    receive_message(&receiver, "/master/beat/subdiv/1", Float(0.75));
    osc.beat_update_master(1.0);
    receive_message(&receiver, "/master/beat/subdiv/1", Float(0.));
    receive_message(&receiver, "/master/beat/trigger/1", Float(1.));
    osc.beat_update_master(1.9);
    receive_message(&receiver, "/master/beat/subdiv/1", Float(1.9_f32 % 1.));
    receive_message(&receiver, "/master/beat/trigger/1", Float(0.));
    osc.phrase_changed_master("Intro");
    receive_message(&receiver, "/master/phrase/current", String("Intro".into()));
    osc.message_toggles.phrase_output_format = OutputFormat::Int;
    osc.next_phrase_changed("Chorus", 0);
    receive_message(&receiver, "/0/phrase/next", Int(3));
    osc.message_toggles.phrase_output_format = OutputFormat::Float;
    osc.phrase_changed("Outro", 1);
    receive_message(&receiver, "/1/phrase/current", Float(5.));
    osc.next_phrase_in_master(8);
    receive_message(&receiver, "/master/phrase/countin", Float(8.));
    osc.send_period_counter = 1;
    osc.time_update_master(20.);
    osc.beat_update_master(2.);
    assert_quiet(&receiver);
    assert_eq!(osc.health().successful, 14);
    assert_eq!(osc.health().failures, 0);
}
