//! From what Settings saved (yggdrasil-conf's lighting.conf) and the desktop's accent colour to what each attached device is
//! told. A device runs the effect itself (its built-in ones), so each change is sent once and nothing runs afterwards.

use yggdrasil_conf::lighting::{self, LightingConf};

use crate::razer::{self, Change, Device, Zone};

/// OpenRazer's effect for a chosen one.
fn razer_effect(e: lighting::Effect) -> razer::Effect {
    match e {
        lighting::Effect::Off => razer::Effect::Off,
        lighting::Effect::Static => razer::Effect::Static,
        lighting::Effect::Spectrum => razer::Effect::Spectrum,
        lighting::Effect::Breathing => razer::Effect::Breathing,
        lighting::Effect::Wave => razer::Effect::Wave,
    }
}

/// The effect a zone shows for the one chosen: that one when the zone has it, else the nearest it has (one colour for
/// breathing, the spectrum for a wave, then one colour, then whatever it does now).
pub fn effect_for(zone: &Zone, wanted: razer::Effect) -> Option<razer::Effect> {
    use razer::Effect as E;
    let has = |e: E| zone.effects.contains(&e);
    let order: &[E] = match wanted {
        E::Off => &[E::Off],
        E::Static => &[E::Static],
        E::Breathing => &[E::Breathing, E::Static],
        E::Spectrum => &[E::Spectrum, E::Static],
        E::Wave => &[E::Wave, E::Spectrum, E::Static],
    };
    order.iter().copied().find(|e| has(*e))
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
            let same = z.effect == Some(effect) && (!effect.coloured() || z.color == light.colour);
            if !same {
                out.push((d.id.clone(), Change::Effect(z.kind, effect, light.colour)));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use razer::{Effect as E, ZoneKind};
    use yggdrasil_conf::lighting::Light;

    fn zone(kind: ZoneKind, effects: &[E], now: Option<E>, color: [u8; 3], brightness: Option<f64>) -> Zone {
        Zone { kind, brightness, effects: effects.to_vec(), effect: now, color }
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
                ("KB1".to_string(), Change::Effect(ZoneKind::Main, E::Static, PURPLE)),
                ("MS1".to_string(), Change::Brightness(ZoneKind::Logo, 100.0)),
                ("MS1".to_string(), Change::Effect(ZoneKind::Logo, E::Static, PURPLE)),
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
        conf.all = Light { effect: lighting::Effect::Wave, colour: [1, 2, 3], brightness: 100 };
        let changes = razer_changes(&conf, PURPLE, &desk());
        assert!(changes.contains(&("KB1".to_string(), Change::Effect(ZoneKind::Main, E::Wave, [1, 2, 3]))));
        // the mouse has no wave: the spectrum, which its logo runs already, so only the wheel changes
        let mouse: Vec<&Change> = changes.iter().filter(|(id, _)| id == "MS1").map(|(_, c)| c).collect();
        assert_eq!(mouse, [&Change::Brightness(ZoneKind::Logo, 100.0), &Change::Effect(ZoneKind::Scroll, E::Spectrum, [1, 2, 3])]);
        conf.all.effect = lighting::Effect::Breathing;
        let changes = razer_changes(&conf, PURPLE, &desk());
        assert!(
            changes.contains(&("MS1".to_string(), Change::Effect(ZoneKind::Logo, E::Static, [1, 2, 3]))),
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
        conf.all = Light { effect: lighting::Effect::Static, colour: PURPLE, brightness: 50 };
        conf.devices.insert("Example Mouse".into(), Light { effect: lighting::Effect::Off, colour: [9, 9, 9], brightness: 10 });
        let changes = razer_changes(&conf, [0; 3], &desk());
        assert_eq!(
            changes,
            [
                ("KB1".to_string(), Change::Brightness(ZoneKind::Main, 50.0)),
                ("KB1".to_string(), Change::Effect(ZoneKind::Main, E::Static, PURPLE)),
                ("MS1".to_string(), Change::Effect(ZoneKind::Logo, E::Off, [9, 9, 9])),
                ("MS1".to_string(), Change::Effect(ZoneKind::Scroll, E::Off, [9, 9, 9])),
            ],
            "off: the brightness is left as it is"
        );
    }
}
