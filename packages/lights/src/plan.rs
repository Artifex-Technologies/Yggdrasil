//! From what Settings saved (yggdrasil-conf's lighting.conf) and the desktop's accent colour to what each attached device is
//! told. A device runs the effect itself (its built-in ones), so each change is sent once and nothing runs afterwards.

use yggdrasil_conf::lighting::{self, LightingConf};

use crate::razer::{self, Change, Device, Motion, Zone};

/// OpenRazer's effect for a chosen one.
fn razer_effect(e: lighting::Effect) -> razer::Effect {
    match e {
        lighting::Effect::Off => razer::Effect::Off,
        lighting::Effect::Static => razer::Effect::Static,
        lighting::Effect::Spectrum => razer::Effect::Spectrum,
        lighting::Effect::Breathing => razer::Effect::Breathing,
        lighting::Effect::Wave => razer::Effect::Wave,
        lighting::Effect::Reactive => razer::Effect::Reactive,
        lighting::Effect::Stars => razer::Effect::Starlight,
        lighting::Effect::Ripple => razer::Effect::Ripple,
    }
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

/// Whether a device has the chosen effect itself, on one of its zones at least (otherwise it shows the nearest it has).
pub fn offers(device: &Device, effect: lighting::Effect) -> bool {
    device.zones.iter().any(|z| z.effects.contains(&razer_effect(effect)))
}

/// What to tell OpenRazer's devices so that each shows what was chosen: (the device's id on the bus, the change). Only what
/// differs from what a device shows now, so a sign-in with nothing changed sends nothing.
pub fn razer_changes(conf: &LightingConf, accent: [u8; 3], devices: &[Device]) -> Vec<(String, Change)> {
    let mut out = vec![];
    for d in devices {
        let light = conf.light_for(&d.name, accent);
        for z in &d.zones {
            if let Some(now) = z.brightness {
                // an effect switched off leaves the brightness alone (it is what the lights come back with)
                if light.effect != lighting::Effect::Off && (now - light.brightness as f64).abs() >= 1.0 {
                    out.push((d.id.clone(), Change::Brightness(z.kind, light.brightness as f64)));
                }
            }
            let Some(effect) = effect_for(z, razer_effect(light.effect)) else { continue };
            let motion = Motion { speed: light.speed, leftwards: light.leftwards };
            if !z.shows(effect, light.colour, motion) {
                out.push((d.id.clone(), Change::Effect(z.kind, effect, light.colour, motion)));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use razer::{Effect as E, ZoneKind};
    use yggdrasil_conf::lighting::{Light, Speed};

    const M: Motion = Motion { speed: Speed::Medium, leftwards: false };

    fn zone(kind: ZoneKind, effects: &[E], now: Option<E>, color: [u8; 3], brightness: Option<f64>) -> Zone {
        // a wave runs to the right and a speed is medium, as from the factory
        Zone { kind, brightness, effects: effects.to_vec(), effect: now, color, speed: Some(2), wave_dir: Some(1) }
    }

    fn device(id: &str, name: &str, kind: &str, zones: Vec<Zone>) -> Device {
        Device { id: id.into(), name: name.into(), kind: kind.into(), zones, dpi: None, poll: None, battery: None }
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
                ("KB1".to_string(), Change::Effect(ZoneKind::Main, E::Static, PURPLE, M)),
                ("MS1".to_string(), Change::Brightness(ZoneKind::Logo, 100.0)),
                ("MS1".to_string(), Change::Effect(ZoneKind::Logo, E::Static, PURPLE, M)),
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
        assert!(changes.contains(&("KB1".to_string(), Change::Effect(ZoneKind::Main, E::Wave, [1, 2, 3], M))));
        // the mouse has no wave: the spectrum, which its logo runs already, so only the wheel changes
        let mouse: Vec<&Change> = changes.iter().filter(|(id, _)| id == "MS1").map(|(_, c)| c).collect();
        assert_eq!(mouse, [&Change::Brightness(ZoneKind::Logo, 100.0), &Change::Effect(ZoneKind::Scroll, E::Spectrum, [1, 2, 3], M)]);
        conf.all.effect = lighting::Effect::Breathing;
        let changes = razer_changes(&conf, PURPLE, &desk());
        assert!(
            changes.contains(&("MS1".to_string(), Change::Effect(ZoneKind::Logo, E::Static, [1, 2, 3], M))),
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
                ("KB1".to_string(), Change::Effect(ZoneKind::Main, E::Static, PURPLE, M)),
                ("MS1".to_string(), Change::Effect(ZoneKind::Logo, E::Off, [9, 9, 9], M)),
                ("MS1".to_string(), Change::Effect(ZoneKind::Scroll, E::Off, [9, 9, 9], M)),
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
            [("KB1".to_string(), Change::Effect(ZoneKind::Main, E::Wave, PURPLE, left))]
        );
        conf.all.leftwards = false;
        assert!(razer_changes(&conf, PURPLE, &full_keyboard()).is_empty());
        // reactive, fast; then only the speed changes: sent again
        conf.all = Light { effect: lighting::Effect::Reactive, speed: Speed::Fast, ..Light::of([1, 2, 3]) };
        let fast = Motion { speed: Speed::Fast, leftwards: false };
        assert_eq!(
            razer_changes(&conf, PURPLE, &full_keyboard()),
            [("KB1".to_string(), Change::Effect(ZoneKind::Main, E::Reactive, [1, 2, 3], fast))]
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
        assert!(matches!(razer_changes(&conf, PURPLE, &now)[..], [(_, Change::Effect(_, E::Starlight, [1, 2, 3], _))]));
        conf.all.effect = lighting::Effect::Ripple;
        assert!(matches!(razer_changes(&conf, PURPLE, &now)[..], [(_, Change::Effect(_, E::Ripple, [1, 2, 3], _))]));
    }

    #[test]
    fn a_mouse_shows_one_colour_for_the_keyboards_effects() {
        let mut conf = LightingConf { match_accent: false, ..Default::default() };
        for e in [lighting::Effect::Reactive, lighting::Effect::Stars, lighting::Effect::Ripple] {
            conf.all = Light { effect: e, ..Light::of([1, 2, 3]) };
            let changes = razer_changes(&conf, PURPLE, &desk());
            assert!(changes.contains(&("MS1".to_string(), Change::Effect(ZoneKind::Logo, E::Static, [1, 2, 3], M))), "{e:?}: {changes:?}");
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
