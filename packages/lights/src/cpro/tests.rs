//! The Commander Pro's lighting commands byte by byte, the request as the helper takes it, finding the device in a made-up
//! /sys, and the exchange against a stand-in device. No test opens a real device.
use super::*;
use std::collections::VecDeque;

fn head(p: &Packet, n: usize) -> &[u8] {
    assert!(p[n..].iter().all(|b| *b == 0), "zero after the command's own bytes: {p:?}");
    &p[..n]
}

#[test]
fn a_built_in_effect_is_six_commands_in_the_devices_order() {
    let e = Effect { mode: Mode::Wave, speed: Speed::Slow, forward: false, colours: vec![[0x7c, 0x54, 0xd6], [0, 0xff, 0x10]] };
    let p = apply(1, 30, &e, 80);
    assert_eq!(p.len(), 6);
    assert_eq!(head(&p[0], 2), [0x37, 1], "the channel's effect groups emptied");
    assert_eq!(head(&p[1], 2), [0x34, 1], "its direct colours cleared");
    assert_eq!(head(&p[2], 3), [0x38, 1, 1], "the device plays the effect itself");
    assert_eq!(
        head(&p[3], 18),
        [0x35, 1, 0, 30, 0x03, 2, 0, 0, 0xff, 0x7c, 0x54, 0xd6, 0, 0xff, 0x10, 0, 0, 0],
        "one group: channel, first LED, count, mode, speed, direction, given colours, no temperature probe, the colours"
    );
    assert_eq!(head(&p[4], 2), [0x33, 0xff], "applied");
    assert_eq!(head(&p[5], 3), [0x39, 1, 80], "brightness in percent");
}

#[test]
fn an_effect_without_colours_of_its_own_takes_the_devices() {
    for (mode, byte) in [(Mode::RainbowWave, 0x00), (Mode::Rainbow, 0x0a)] {
        let p = apply(0, 10, &Effect { mode, speed: Speed::Fast, forward: true, colours: vec![] }, 100);
        assert_eq!(head(&p[3], 9), [0x35, 0, 0, 10, byte, 0, 1, 0, 0xff]);
    }
    // an effect that shows colours, given none, uses random ones
    let p = apply(0, 10, &Effect { mode: Mode::Pulse, speed: Speed::Medium, forward: true, colours: vec![] }, 100);
    assert_eq!(head(&p[3], 9), [0x35, 0, 0, 10, 0x02, 1, 1, 1, 0xff]);
}

#[test]
fn every_mode_has_its_number_name_and_colour_count() {
    let all = [
        (Mode::RainbowWave, 0x00, "rainbow-wave", 0),
        (Mode::Shift, 0x01, "shift", 2),
        (Mode::Pulse, 0x02, "pulse", 2),
        (Mode::Wave, 0x03, "wave", 2),
        (Mode::Static, 0x04, "static", 1),
        (Mode::Visor, 0x06, "visor", 2),
        (Mode::Marquee, 0x07, "marquee", 1),
        (Mode::Blink, 0x08, "blink", 2),
        (Mode::Sequential, 0x09, "sequential", 1),
        (Mode::Rainbow, 0x0a, "rainbow", 0),
    ];
    for (m, byte, name, colours) in all {
        assert_eq!((m.byte(), m.name(), m.colours()), (byte, name, colours));
        assert_eq!(Mode::named(name), Some(m));
    }
    assert_eq!(Mode::named("temperature"), None, "it needs the fan side's probes: not offered");
    assert_eq!(Mode::named("Static"), None);
}

#[test]
fn hidraw_gets_the_command_behind_one_zero_byte() {
    let f = frame(&apply(0, 1, &Effect::off(), 0)[4]);
    assert_eq!(f.len(), 65);
    assert_eq!(f[..3], [0, 0x33, 0xff]);
}

fn req(a: &[&str]) -> Result<Request, String> {
    request(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
}

#[test]
fn the_request_names_a_channel_its_leds_and_an_effect() {
    let r = req(&["2", "30", "wave", "--colours", "7c54d6,00FF10", "--speed", "slow", "--backward", "--brightness", "80"]).unwrap();
    assert_eq!((r.channel, r.leds, r.brightness), (1, 30, 80), "channels are 1 and 2 to people, 0 and 1 to the device");
    assert_eq!(
        r.effect,
        Effect { mode: Mode::Wave, speed: Speed::Slow, forward: false, colours: vec![[0x7c, 0x54, 0xd6], [0, 0xff, 0x10]] }
    );
    let r = req(&["1", "204", "static", "--colours", "#7C54D6"]).unwrap();
    assert_eq!((r.channel, r.leds, r.brightness), (0, 204, 100));
    assert_eq!(r.effect, Effect { mode: Mode::Static, speed: Speed::Medium, forward: true, colours: vec![[0x7c, 0x54, 0xd6]] });
    assert_eq!(req(&["1", "10", "off"]).unwrap().effect, Effect::off(), "off is static black");
}

#[test]
fn the_kind_of_led_on_a_channel_can_be_told_first() {
    // iCUE tells the device which LED chips a channel drives; without it a strip of the other kind stays dark
    let r = req(&["1", "10", "static", "--colours", "7c54d6", "--leds", "ucs1903"]).unwrap();
    assert_eq!(r.kind, Some(Kind::Ucs1903));
    let p = commands(&r);
    assert_eq!(p.len(), 7);
    assert_eq!(head(&p[0], 3), [0x3b, 0, 2], "the port's LED type, before anything is shown on it");
    assert_eq!(head(&p[1], 2), [0x37, 0]);
    let r = req(&["2", "10", "static", "--leds", "ws2812b"]).unwrap();
    assert_eq!(head(&commands(&r)[0], 3), [0x3b, 1, 1]);
    // not told: the device's own idea of it is left alone
    let r = req(&["1", "10", "static"]).unwrap();
    assert_eq!((r.kind, commands(&r).len()), (None, 6));
    assert!(req(&["1", "10", "static", "--leds", "neopixel"]).is_err());
}

#[test]
fn anything_else_is_refused() {
    for bad in [
        &["0", "10", "static"][..],
        &["3", "10", "static"],
        &["1", "0", "static"],
        &["1", "205", "static"],
        &["1", "ten", "static"],
        &["1", "10", "temperature"],
        &["1", "10", "static", "--colours", "red"],
        &["1", "10", "static", "--colours", "7c54d"],
        &["1", "10", "static", "--colours", "7c54d6,000000"],
        &["1", "10", "rainbow", "--colours", "7c54d6"],
        &["1", "10", "static", "--speed", "warp"],
        &["1", "10", "static", "--brightness", "101"],
        &["1", "10", "static", "--fan", "1"],
        &["1", "10"],
        &["1", "10", "static", "extra"],
    ] {
        assert!(req(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn the_device_is_found_by_its_usb_ids_in_sys() {
    let d = std::env::temp_dir().join(format!("lights-cpro-sys-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    for (node, id) in [("hidraw0", "0003:00001532:000000AA"), ("hidraw1", "0003:00001B1C:00000C10"), ("hidraw2", "0003:00001B1C:00001B5C")]
    {
        let p = d.join("class/hidraw").join(node).join("device");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("uevent"), format!("DRIVER=x\nHID_ID={id}\nHID_NAME=Something\n")).unwrap();
    }
    assert_eq!(find(&d), vec![std::path::PathBuf::from("/dev/hidraw1")], "the Commander Pro only, not another Corsair device");
    assert!(find(&d.join("nowhere")).is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

/// A device that writes down what it is sent and answers from a list (None: no answer in time).
struct Stand {
    sent: Vec<Vec<u8>>,
    answers: VecDeque<Option<[u8; 16]>>,
    stale: usize,
}

impl Port for Stand {
    fn drain(&mut self) -> std::io::Result<usize> {
        Ok(std::mem::take(&mut self.stale))
    }
    fn send(&mut self, frame: &[u8; 65]) -> std::io::Result<()> {
        self.sent.push(frame.to_vec());
        Ok(())
    }
    fn answer(&mut self) -> std::io::Result<Option<[u8; 16]>> {
        Ok(self.answers.pop_front().flatten())
    }
}

#[test]
fn each_command_is_sent_once_and_its_answer_told_apart() {
    let ok = Some([0u8; 16]);
    let mut no = [0u8; 16];
    no[0] = 1;
    // the fan driver took one answer (none came back), and the device refused one
    let mut s = Stand { sent: vec![], answers: VecDeque::from([ok, None, ok, Some(no), ok, ok]), stale: 2 };
    let packets = apply(0, 10, &Effect::off(), 50);
    let r = exchange(&mut s, &packets).unwrap();
    assert_eq!(s.sent.len(), 6, "never sent twice: a second copy would add a second effect group");
    assert_eq!(s.sent[3][..3], [0, 0x35, 0]);
    assert_eq!(r, Report { sent: 6, accepted: 4, refused: vec![0x35], unanswered: 1, stale: 2 });
    assert!(!r.done(), "a refused command: the effect is not what was asked");
    assert!(
        Report { sent: 6, accepted: 5, refused: vec![], unanswered: 1, stale: 0 }.done(),
        "an answer the fan driver took is no failure"
    );
}

#[test]
fn one_live_frame_is_the_channel_in_software_mode_three_colour_packets_and_a_commit() {
    // how iCUE lights a channel: the colours sent live, not an effect the device stores. One frame only (never a stream beside
    // the fan driver); the device goes back to its own effect by itself after a short while.
    let p = flash(1, 3, [0x7c, 0x54, 0xd6]);
    assert_eq!(p.len(), 5);
    assert_eq!(head(&p[0], 3), [0x38, 1, 2], "the channel plays what it is sent");
    assert_eq!(head(&p[1], 8), [0x32, 1, 0, 3, 0, 0x7c, 0x7c, 0x7c], "red for LEDs 0 to 2");
    assert_eq!(head(&p[2], 8), [0x32, 1, 0, 3, 1, 0x54, 0x54, 0x54], "green");
    assert_eq!(head(&p[3], 8), [0x32, 1, 0, 3, 2, 0xd6, 0xd6, 0xd6], "blue");
    assert_eq!(head(&p[4], 2), [0x33, 0xff]);
    assert_eq!(flash(0, 200, [1, 2, 3])[1][3], 50, "one packet's worth of LEDs at most");
}

#[test]
fn reading_asks_the_firmware_and_each_channels_led_groups_and_changes_nothing() {
    let p = read();
    assert_eq!(p.len(), 3);
    assert_eq!(head(&p[0], 1), [0x02], "the firmware's version");
    assert_eq!(head(&p[1], 2), [0x30, 0], "channel 1's LED groups");
    assert_eq!(head(&p[2], 2), [0x30, 1]);
}

#[test]
fn the_raw_answers_come_back_in_order_for_a_diagnosis() {
    let mut a = [0u8; 16];
    a[1] = 9;
    let mut s = Stand { sent: vec![], answers: VecDeque::from([Some(a), None, Some([0u8; 16])]), stale: 0 };
    let got = answers(&mut s, &read()).unwrap();
    assert_eq!(got, vec![Some(a), None, Some([0u8; 16])]);
    assert_eq!(s.sent.len(), 3);
}

#[test]
fn the_helper_takes_read_and_flash_beside_an_effect() {
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(ask(&v(&["read"])), Ok(Ask::Read));
    assert_eq!(ask(&v(&["flash", "2", "30", "7C54D6"])), Ok(Ask::Flash(1, 30, [0x7c, 0x54, 0xd6])));
    assert!(matches!(ask(&v(&["1", "10", "static"])), Ok(Ask::Effect(_))));
    for bad in [
        &["read", "x"][..],
        &["flash", "3", "30", "7C54D6"],
        &["flash", "1", "0", "7C54D6"],
        &["flash", "1", "30"],
        &["flash", "1", "30", "purple"],
    ] {
        assert!(ask(&v(bad)).is_err(), "{bad:?}");
    }
}
