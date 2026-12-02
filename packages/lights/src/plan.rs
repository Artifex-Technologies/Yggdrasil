//! From what Settings saved (yggdrasil-conf's lighting.conf) and the desktop's accent colour to what each attached device is
//! told. A device runs the effect itself (its built-in ones), so each change is sent once and nothing runs afterwards; only an
//! effect a device lacks and can take frames for is drawn by the lighting service (`drawn`, draw.rs).

use yggdrasil_conf::lighting::{self, Colours, Light, LightingConf};

use crate::draw::{Drawn, Job};
use crate::razer::{self, Change, Device, Motion, Paint, Zone};

/// OpenRazer's effect for a chosen one; None for one no device has (flame: drawn, or one colour where it cannot be).
fn razer_effect(e: lighting::Effect) -> Option<razer::Effect> {
    match e {
        lighting::Effect::Off => Some(razer::Effect::Off),
        lighting::Effect::Static => Some(razer::Effect::Static),
        lighting::Effect::Spectrum => Some(razer::Effect::Spectrum),
        lighting::Effect::Breathing => Some(razer::Effect::Breathing),
        lighting::Effect::Wave => Some(razer::Effect::Wave),
        lighting::Effect::Reactive => Some(razer::Effect::Reactive),
        lighting::Effect::Stars => Some(razer::Effect::Starlight),
        lighting::Effect::Ripple => Some(razer::Effect::Ripple),
        lighting::Effect::Flame => None,
    }
}

/// The effect drawn for a device: one it does not have itself (on any zone) and that can be drawn, on a device that takes
/// whole frames (flame anywhere; stars and breathing on a mouse). None: the device shows what it has.
pub fn drawn_effect(device: &Device, effect: lighting::Effect) -> Option<Drawn> {
    device.matrix?;
    let drawn = match effect {
        lighting::Effect::Flame => Drawn::Flame,
        lighting::Effect::Stars => Drawn::Stars,
        lighting::Effect::Breathing => Drawn::Breathing,
        _ => return None,
    };
    (!offers(device, effect)).then_some(drawn)
}

/// Whether a device can show the effect: its own, or drawn for it.
pub fn can_show(device: &Device, effect: lighting::Effect) -> bool {
    offers(device, effect) || drawn_effect(device, effect).is_some()
}

/// What the lighting service draws: one job for each device that shows a drawn effect.
pub fn drawn(conf: &LightingConf, accent: [u8; 3], devices: &[Device]) -> Vec<Job> {
    devices
        .iter()
        .filter_map(|d| {
            let light = conf.light_for(&d.name, accent);
            let effect = drawn_effect(d, light.effect)?;
            let (rows, cols) = d.matrix?;
            let colours = light.shown_colours();
            let second = if colours == Colours::Two { light.colour2 } else { [0; 3] };
            let paint = Paint { colours, first: light.colour, second };
            Some(Job { id: d.id.clone(), rows, cols, effect, paint, speed: light.speed })
        })
        .collect()
}

/// The effect a zone shows for the one chosen: that one when the zone has it, else the nearest it has (one colour for
/// breathing, reactive and stars; the spectrum, then one colour, for a wave; reactive, then one colour, for a ripple). None:
/// the zone has none of them and is left as it is.
pub fn effect_for(zone: &Zone, wanted: razer::Effect) -> Option<razer::Effect> {
    use razer::Effect as E;
    let has = |e: E| zone.effects.contains(&e);
    let order: &[E] = match wanted {
        E::Off => &[E::Off],
        E::Static => &[E::Static],
        E::Breathing => &[E::Breathing, E::Static],
        E::Spectrum => &[E::Spectrum, E::Static],
        E::Wave => &[E::Wave, E::Spectrum, E::Static],
        E::Reactive => &[E::Reactive, E::Static],
        E::Starlight => &[E::Starlight, E::Static],
        E::Ripple => &[E::Ripple, E::Reactive, E::Static],
    };
    order.iter().copied().find(|e| has(*e))
}

/// The changes to make while the idle watch holds the lights off for a dimmed screen (`held`: yggdrasil_conf::lighting's
/// `held_off`): colours and effects, no brightness. The idle watch remembered each brightness and puts it back when someone
/// returns; raising one here would light the room behind a dark screen.
pub fn while_held_off(changes: Vec<(String, Change)>, held: bool) -> Vec<(String, Change)> {
    if !held {
        return changes;
    }
    changes.into_iter().filter(|(_, c)| !matches!(c, Change::Brightness(..))).collect()
}

/// Whether a device has the chosen effect itself, on one of its zones at least (otherwise it shows the nearest it has, or it
/// is drawn for it).
pub fn offers(device: &Device, effect: lighting::Effect) -> bool {
    razer_effect(effect).is_some_and(|e| device.zones.iter().any(|z| z.effects.contains(&e)))
}

/// The colours a device can show an effect in: one, and two or random ones where one of its zones has them that way (every
/// one the effect has, when it is drawn).
pub fn colours_offered(device: &Device, effect: lighting::Effect) -> Vec<Colours> {
    if drawn_effect(device, effect).is_some() {
        return effect.colours().to_vec();
    }
    let has = |c: Colours| razer_effect(effect).is_some_and(|e| device.zones.iter().any(|z| z.has(e, c)));
    effect.colours().iter().copied().filter(|c| *c == Colours::One || has(*c)).collect()
}

/// The colours a zone shows an effect in: the ones chosen where it has the effect that way, else one (the first).
fn paint_for(zone: &Zone, effect: razer::Effect, light: &Light) -> Paint {
    let wanted = light.shown_colours();
    let colours = if zone.has(effect, wanted) { wanted } else { Colours::One };
    Paint { colours, first: light.colour, second: if colours == Colours::Two { light.colour2 } else { [0; 3] } }
}

/// What to tell OpenRazer's devices so that each shows what was chosen: (the device's id on the bus, the change). Only what
/// differs from what a device shows now, so a sign-in with nothing changed sends nothing. A device whose effect is drawn
/// (`drawn`) gets its brightness only: the frames cover every light.
pub fn razer_changes(conf: &LightingConf, accent: [u8; 3], devices: &[Device]) -> Vec<(String, Change)> {
    let mut out = vec![];
    for d in devices {
        let light = conf.light_for(&d.name, accent);
        let drawn = drawn_effect(d, light.effect).is_some();
        for z in &d.zones {
            if let Some(now) = z.brightness {
                // an effect switched off leaves the brightness alone (it is what the lights come back with)
                if light.effect != lighting::Effect::Off && (now - light.brightness as f64).abs() >= 1.0 {
                    out.push((d.id.clone(), Change::Brightness(z.kind, light.brightness as f64)));
                }
            }
            if drawn {
                continue;
            }
            // a flame where it cannot be drawn: one colour
            let wanted = razer_effect(light.effect).unwrap_or(razer::Effect::Static);
            let Some(effect) = effect_for(z, wanted) else { continue };
            let motion = Motion { speed: light.speed, leftwards: light.leftwards };
            let paint = paint_for(z, effect, &light);
            if !z.shows(effect, paint, motion) {
                out.push((d.id.clone(), Change::Effect(z.kind, effect, paint, motion)));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::Drawn;
    use razer::{Effect as E, ZoneKind};
    use yggdrasil_conf::lighting::Speed;

    const M: Motion = Motion { speed: Speed::Medium, leftwards: false };

    fn zone(kind: ZoneKind, effects: &[E], now: Option<E>, color: [u8; 3], brightness: Option<f64>) -> Zone {
        // a wave runs to the right and a speed is medium, as from the factory
        Zone {
            kind,
            brightness,
            effects: effects.to_vec(),
            effect: now,
            color,
            colours: Colours::One,
            color2: [0; 3],
            two: vec![],
            random: vec![],
            speed: Some(2),
            wave_dir: Some(1),
        }
    }

    fn device(id: &str, name: &str, kind: &str, zones: Vec<Zone>) -> Device {
        Device { id: id.into(), name: name.into(), kind: kind.into(), zones, dpi: None, poll: None, battery: None, matrix: None }
    }

    const PURPLE: [u8; 3] = [0x7c, 0x54, 0xd6];

    /// A keyboard that cycles the spectrum (as it comes from the factory) and a mouse with a logo and a wheel.
    fn desk() -> Vec<Device> {
        vec![
            device(
                "KB1",
                "Example Keyboard",
                "keyboard",
                vec![zone(
                    ZoneKind::Main,
                    &[E::Off, E::Static, E::Spectrum, E::Breathing, E::Wave],
                    Some(E::Spectrum),
                    [0, 255, 0],
                    Some(100.0),
                )],
            ),
            device(
                "MS1",
                "Example Mouse",
                "mouse",
                vec![
                    zone(ZoneKind::Logo, &[E::Off, E::Static, E::Spectrum], Some(E::Spectrum), [0, 255, 0], Some(40.0)),
                    zone(ZoneKind::Scroll, &[E::Off, E::Static, E::Spectrum], Some(E::Static), PURPLE, None),
                ],
            ),
        ]
    }

    #[test]
    fn by_default_every_device_shows_the_desktops_colour() {
        let changes = razer_changes(&LightingConf::default(), PURPLE, &desk());
        assert_eq!(
            changes,
            [
                ("KB1".to_string(), Change::Effect(ZoneKind::Main, E::Static, Paint::one(PURPLE), M)),
                ("MS1".to_string(), Change::Brightness(ZoneKind::Logo, 100.0)),
                ("MS1".to_string(), Change::Effect(ZoneKind::Logo, E::Static, Paint::one(PURPLE), M)),
            ],
            "the wheel shows it already and the keyboard is at full brightness: nothing is sent for those"
        );
        // once applied, a second sign-in sends nothing
        let mut now = desk();
        now[0].zones[0].effect = Some(E::Static);
        now[0].zones[0].color = PURPLE;
        now[1].zones[0] = zone(ZoneKind::Logo, &[E::Off, E::Static, E::Spectrum], Some(E::Static), PURPLE, Some(100.0));
        assert!(razer_changes(&LightingConf::default(), PURPLE, &now).is_empty());
        // the accent changes in Appearance: the lights follow
        let orange = [255, 136, 0];
        assert_eq!(razer_changes(&LightingConf::default(), orange, &now).len(), 3);
    }

    #[test]
    fn a_device_gets_the_nearest_effect_it_has() {
        let mut conf = LightingConf { match_accent: false, ..Default::default() };
        conf.all = Light { effect: lighting::Effect::Wave, ..Light::of([1, 2, 3]) };
        let changes = razer_changes(&conf, PURPLE, &desk());
        assert!(changes.contains(&("KB1".to_string(), Change::Effect(ZoneKind::Main, E::Wave, Paint::one([1, 2, 3]), M))));
        // the mouse has no wave: the spectrum, which its logo runs already, so only the wheel changes
        let mouse: Vec<&Change> = changes.iter().filter(|(id, _)| id == "MS1").map(|(_, c)| c).collect();
        assert_eq!(
            mouse,
            [&Change::Brightness(ZoneKind::Logo, 100.0), &Change::Effect(ZoneKind::Scroll, E::Spectrum, Paint::one([1, 2, 3]), M)]
        );
        conf.all.effect = lighting::Effect::Breathing;
        let changes = razer_changes(&conf, PURPLE, &desk());
        assert!(
            changes.contains(&("MS1".to_string(), Change::Effect(ZoneKind::Logo, E::Static, Paint::one([1, 2, 3]), M))),
            "breathing: one colour there"
        );
        // a zone that can do nothing asked for is left as it is
        let odd = vec![device("X", "Odd", "mousemat", vec![zone(ZoneKind::Main, &[E::Spectrum], Some(E::Spectrum), [0; 3], None)])];
        conf.all.effect = lighting::Effect::Off;
        assert!(razer_changes(&conf, PURPLE, &odd).is_empty());
    }

    #[test]
    fn devices_set_one_by_one_and_lights_switched_off() {
        let mut conf = LightingConf { match_accent: false, together: false, ..Default::default() };
        conf.all = Light { brightness: 50, ..Light::of(PURPLE) };
        conf.devices.insert("Example Mouse".into(), Light { effect: lighting::Effect::Off, brightness: 10, ..Light::of([9, 9, 9]) });
        let changes = razer_changes(&conf, [0; 3], &desk());
        assert_eq!(
            changes,
            [
                ("KB1".to_string(), Change::Brightness(ZoneKind::Main, 50.0)),
                ("KB1".to_string(), Change::Effect(ZoneKind::Main, E::Static, Paint::one(PURPLE), M)),
                ("MS1".to_string(), Change::Effect(ZoneKind::Logo, E::Off, Paint::one([9, 9, 9]), M)),
                ("MS1".to_string(), Change::Effect(ZoneKind::Scroll, E::Off, Paint::one([9, 9, 9]), M)),
            ],
            "off: the brightness is left as it is"
        );
    }

    /// A keyboard with every effect, showing a wave to the right.
    fn full_keyboard() -> Vec<Device> {
        vec![device("KB1", "Example Keyboard", "keyboard", vec![zone(ZoneKind::Main, &E::ALL, Some(E::Wave), [0; 3], Some(100.0))])]
    }

    #[test]
    fn the_keyboards_own_effects_with_their_speed_and_a_waves_way() {
        let mut conf = LightingConf { match_accent: false, ..Default::default() };
        // the wave it runs already, the other way: sent; the same way: nothing
        conf.all = Light { effect: lighting::Effect::Wave, leftwards: true, ..Light::of(PURPLE) };
        let left = Motion { speed: Speed::Medium, leftwards: true };
        assert_eq!(
            razer_changes(&conf, PURPLE, &full_keyboard()),
            [("KB1".to_string(), Change::Effect(ZoneKind::Main, E::Wave, Paint::one(PURPLE), left))]
        );
        conf.all.leftwards = false;
        assert!(razer_changes(&conf, PURPLE, &full_keyboard()).is_empty());
        // reactive, fast; then only the speed changes: sent again
        conf.all = Light { effect: lighting::Effect::Reactive, speed: Speed::Fast, ..Light::of([1, 2, 3]) };
        let fast = Motion { speed: Speed::Fast, leftwards: false };
        assert_eq!(
            razer_changes(&conf, PURPLE, &full_keyboard()),
            [("KB1".to_string(), Change::Effect(ZoneKind::Main, E::Reactive, Paint::one([1, 2, 3]), fast))]
        );
        let mut now = full_keyboard();
        now[0].zones[0].effect = Some(E::Reactive);
        now[0].zones[0].color = [1, 2, 3];
        now[0].zones[0].speed = Some(1);
        assert!(razer_changes(&conf, PURPLE, &now).is_empty(), "shown already, at that speed");
        conf.all.speed = Speed::Slow;
        assert_eq!(razer_changes(&conf, PURPLE, &now).len(), 1, "the speed alone");
        // stars and a ripple by their names there
        conf.all.effect = lighting::Effect::Stars;
        assert!(matches!(
            razer_changes(&conf, PURPLE, &now)[..],
            [(_, Change::Effect(_, E::Starlight, Paint { first: [1, 2, 3], .. }, _))]
        ));
        conf.all.effect = lighting::Effect::Ripple;
        assert!(matches!(razer_changes(&conf, PURPLE, &now)[..], [(_, Change::Effect(_, E::Ripple, Paint { first: [1, 2, 3], .. }, _))]));
    }

    #[test]
    fn a_mouse_shows_one_colour_for_the_keyboards_effects() {
        let mut conf = LightingConf { match_accent: false, ..Default::default() };
        for e in [lighting::Effect::Reactive, lighting::Effect::Stars, lighting::Effect::Ripple] {
            conf.all = Light { effect: e, ..Light::of([1, 2, 3]) };
            let changes = razer_changes(&conf, PURPLE, &desk());
            assert!(
                changes.contains(&("MS1".to_string(), Change::Effect(ZoneKind::Logo, E::Static, Paint::one([1, 2, 3]), M))),
                "{e:?}: {changes:?}"
            );
            assert!(
                changes.iter().all(|(id, c)| id != "KB1" || matches!(c, Change::Effect(_, E::Static, ..))),
                "that keyboard has none of them either"
            );
        }
        // a keyboard with reactive but no ripple shows reactive for a ripple
        let kb =
            vec![device("KB2", "Other", "keyboard", vec![zone(ZoneKind::Main, &[E::Static, E::Reactive], Some(E::Static), [0; 3], None)])];
        conf.all.effect = lighting::Effect::Ripple;
        assert!(matches!(razer_changes(&conf, PURPLE, &kb)[..], [(_, Change::Effect(_, E::Reactive, ..))]));
    }

    /// A keyboard that has breathing and stars in two colours and random ones, and a random ripple.
    fn two_colour_keyboard() -> Vec<Device> {
        let mut d = full_keyboard();
        d[0].zones[0].two = vec![E::Breathing, E::Starlight];
        d[0].zones[0].random = vec![E::Breathing, E::Starlight, E::Ripple];
        d
    }

    #[test]
    fn two_colours_and_random_ones_where_a_device_has_them() {
        let (red, blue) = ([255, 0, 0], [0, 0, 255]);
        let mut conf = LightingConf { match_accent: false, ..Default::default() };
        conf.all = Light { effect: lighting::Effect::Breathing, colours: Colours::Two, colour2: blue, ..Light::of(red) };
        let two = Paint { colours: Colours::Two, first: red, second: blue };
        assert_eq!(
            razer_changes(&conf, PURPLE, &two_colour_keyboard()),
            [("KB1".to_string(), Change::Effect(ZoneKind::Main, E::Breathing, two, M))]
        );
        // shown already: nothing; the second colour changes: sent again
        let mut now = two_colour_keyboard();
        let z = &mut now[0].zones[0];
        (z.effect, z.colours, z.color, z.color2) = (Some(E::Breathing), Colours::Two, red, blue);
        assert!(razer_changes(&conf, PURPLE, &now).is_empty());
        conf.all.colour2 = [0, 255, 0];
        assert_eq!(razer_changes(&conf, PURPLE, &now).len(), 1);
        // random stars at their speed; a random ripple
        conf.all = Light { effect: lighting::Effect::Stars, colours: Colours::Random, speed: Speed::Fast, ..conf.all };
        assert!(matches!(
            razer_changes(&conf, PURPLE, &now)[..],
            [(_, Change::Effect(_, E::Starlight, Paint { colours: Colours::Random, .. }, Motion { speed: Speed::Fast, .. }))]
        ));
        conf.all.effect = lighting::Effect::Ripple;
        assert!(matches!(
            razer_changes(&conf, PURPLE, &now)[..],
            [(_, Change::Effect(_, E::Ripple, Paint { colours: Colours::Random, .. }, _))]
        ));
        // a ripple has no second colour: two asked, one shown
        conf.all.colours = Colours::Two;
        assert!(matches!(
            razer_changes(&conf, PURPLE, &now)[..],
            [(_, Change::Effect(_, E::Ripple, Paint { colours: Colours::One, .. }, _))]
        ));
        // a keyboard with breathing in one colour only shows the first colour; the mouse, without breathing, one colour
        conf.all = Light { effect: lighting::Effect::Breathing, colours: Colours::Random, ..Light::of(red) };
        let changes = razer_changes(&conf, PURPLE, &full_keyboard());
        assert_eq!(changes, [("KB1".to_string(), Change::Effect(ZoneKind::Main, E::Breathing, Paint::one(red), M))]);
        assert!(
            razer_changes(&conf, PURPLE, &desk()).contains(&("MS1".into(), Change::Effect(ZoneKind::Logo, E::Static, Paint::one(red), M)))
        );
        // following the desktop: the first colour is the accent, the second stays mine
        conf = LightingConf::default();
        conf.all = Light { effect: lighting::Effect::Breathing, colours: Colours::Two, colour2: blue, ..Light::of(red) };
        assert!(matches!(
            razer_changes(&conf, PURPLE, &two_colour_keyboard())[..],
            [(_, Change::Effect(_, E::Breathing, Paint { colours: Colours::Two, first: PURPLE, second: [0, 0, 255] }, _))]
        ));
    }

    #[test]
    fn the_colours_a_device_offers_for_an_effect() {
        use lighting::Effect as L;
        let kb = &two_colour_keyboard()[0];
        assert_eq!(colours_offered(kb, L::Breathing), Colours::ALL);
        assert_eq!(colours_offered(kb, L::Ripple), [Colours::One, Colours::Random]);
        assert_eq!(colours_offered(kb, L::Reactive), [Colours::One]);
        assert!(colours_offered(kb, L::Wave).is_empty(), "a wave takes no colour");
        assert_eq!(colours_offered(&full_keyboard()[0], L::Stars), [Colours::One], "stars in one colour only");
    }

    /// My desk with frames: the keyboard 6 x 22 and the mouse 1 x 13, as OpenRazer says for mine.
    fn desk_with_frames() -> Vec<Device> {
        let mut d = desk();
        d[0].matrix = Some((6, 22));
        d[1].matrix = Some((1, 13));
        d
    }

    #[test]
    fn effects_a_device_lacks_are_drawn_where_it_takes_frames() {
        use lighting::Effect as L;
        let mut conf = LightingConf { match_accent: false, ..Default::default() };
        // a flame: drawn on both; the devices get no effect, only the brightness
        conf.all = Light { effect: L::Flame, ..Light::of([255, 80, 0]) };
        let jobs = drawn(&conf, PURPLE, &desk_with_frames());
        assert_eq!(
            jobs.iter().map(|j| (j.id.as_str(), j.rows, j.cols, j.effect)).collect::<Vec<_>>(),
            [("KB1", 6, 22, Drawn::Flame), ("MS1", 1, 13, Drawn::Flame)]
        );
        assert_eq!(jobs[0].paint, Paint::one([255, 80, 0]));
        assert_eq!(
            razer_changes(&conf, PURPLE, &desk_with_frames()),
            [("MS1".to_string(), Change::Brightness(ZoneKind::Logo, 100.0))],
            "the frames cover every light"
        );
        // without frames: one colour, nothing drawn
        assert!(drawn(&conf, PURPLE, &desk()).is_empty());
        assert!(razer_changes(&conf, PURPLE, &desk())
            .contains(&("KB1".into(), Change::Effect(ZoneKind::Main, E::Static, Paint::one([255, 80, 0]), M))));
        // breathing: the keyboard's own, drawn on the mouse, which has none, in two colours
        conf.all = Light { effect: L::Breathing, colours: Colours::Two, colour2: [0, 0, 255], ..Light::of([255, 0, 0]) };
        let jobs = drawn(&conf, PURPLE, &desk_with_frames());
        assert_eq!(jobs.len(), 1);
        assert_eq!((jobs[0].id.as_str(), jobs[0].effect), ("MS1", Drawn::Breathing));
        assert_eq!(jobs[0].paint, Paint { colours: Colours::Two, first: [255, 0, 0], second: [0, 0, 255] });
        let changes = razer_changes(&conf, PURPLE, &desk_with_frames());
        assert!(changes.iter().all(|(id, c)| id == "KB1" || matches!(c, Change::Brightness(..))), "{changes:?}");
        // stars on a keyboard with starlight: its own; on the mouse: drawn, at the speed chosen
        conf.all = Light { effect: L::Stars, colours: Colours::Random, speed: Speed::Slow, ..Light::of([255, 0, 0]) };
        let mut desk = desk_with_frames();
        desk[0].zones[0].effects.push(E::Starlight);
        let jobs = drawn(&conf, PURPLE, &desk);
        assert_eq!(jobs.iter().map(|j| (j.id.as_str(), j.effect, j.speed)).collect::<Vec<_>>(), [("MS1", Drawn::Stars, Speed::Slow)]);
        assert_eq!(jobs[0].paint.colours, Colours::Random);
        // nothing else is ever drawn
        for e in [L::Off, L::Static, L::Spectrum, L::Wave, L::Reactive, L::Ripple] {
            conf.all.effect = e;
            assert!(drawn(&conf, PURPLE, &desk).is_empty(), "{e:?}");
        }
        // each device its own: the keyboard's flame drawn, the mouse one colour
        let mut conf = LightingConf { match_accent: false, together: false, ..Default::default() };
        conf.devices.insert("Example Keyboard".into(), Light { effect: L::Flame, ..Light::of([1, 2, 3]) });
        let jobs = drawn(&conf, PURPLE, &desk_with_frames());
        assert_eq!(jobs.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(), ["KB1"]);
        // following the desktop: a flame in the accent colour
        let conf = LightingConf { all: Light { effect: L::Flame, ..Light::of([1, 2, 3]) }, ..Default::default() };
        assert!(drawn(&conf, PURPLE, &desk_with_frames()).iter().all(|j| j.paint.first == PURPLE));
    }

    #[test]
    fn what_a_device_can_show_drawn_or_its_own() {
        use lighting::Effect as L;
        let d = desk_with_frames();
        assert!(can_show(&d[0], L::Flame) && can_show(&d[1], L::Flame) && can_show(&d[1], L::Stars) && can_show(&d[1], L::Breathing));
        assert!(!can_show(&d[1], L::Reactive), "nothing to press on a mouse");
        assert!(!offers(&d[1], L::Flame) && !offers(&d[0], L::Flame), "no device has a flame of its own");
        assert!(!can_show(&desk()[1], L::Flame), "no frames: no flame");
        assert_eq!(colours_offered(&d[1], L::Stars), Colours::ALL, "drawn: every colour the effect has");
        assert_eq!(colours_offered(&d[0], L::Flame), [Colours::One, Colours::Two]);
        assert_eq!(colours_offered(&desk()[1], L::Flame), [Colours::One]);
    }

    #[test]
    fn which_effects_a_device_has_itself() {
        let d = desk();
        assert!(offers(&d[0], lighting::Effect::Wave) && offers(&d[1], lighting::Effect::Spectrum));
        assert!(!offers(&d[1], lighting::Effect::Wave) && !offers(&d[0], lighting::Effect::Ripple));
        assert!(offers(&full_keyboard()[0], lighting::Effect::Stars));
    }

    /// While the idle watch has the lights off for a dimmed screen (it remembers each brightness and puts it back), nothing
    /// here may switch them on again: colours and effects still go, a brightness does not.
    #[test]
    fn while_the_lights_are_held_off_no_brightness_is_sent() {
        let changes = razer_changes(&LightingConf::default(), PURPLE, &desk());
        assert!(changes.iter().any(|(_, c)| matches!(c, Change::Brightness(..))), "the mouse's logo would be raised");
        let held = while_held_off(changes.clone(), true);
        assert!(held.iter().all(|(_, c)| !matches!(c, Change::Brightness(..))), "{held:?}");
        assert_eq!(held.len(), changes.len() - 1, "the colours still go");
        assert_eq!(while_held_off(changes.clone(), false), changes, "not held: as planned");
    }
}
