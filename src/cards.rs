//! Finds a sound card again after a change between ALSA and PipeWire, which give
//! it different names. PipeWire builds the name of a node from the name that udev
//! gives the card, so the kernel can tell which card a node belongs to.

use std::fs;

const PIPEWIRE: &str = "pipewire:";

pub struct Card {
    index: u32,
    /// The name in the ALSA device IDs, such as `X18XR18`.
    id: String,
    /// What ALSA shows to people, such as `X18/XR18`.
    name: String,
    /// The part of a PipeWire name that belongs to the card.
    bus: Option<String>,
    /// Vendor and product, only for USB.
    product: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Match {
    Found(usize),
    Missing,
    /// The card is there, but it could just as well be another one.
    Ambiguous,
}

/// Containers usually hide `/proc/asound`, so most of this comes from `/sys`.
pub fn cards() -> Vec<Card> {
    let names = fs::read_to_string("/proc/asound/cards").unwrap_or_default();
    let list = fs::read_dir("/sys/class/sound").into_iter().flatten();
    list.flatten()
        .filter_map(|entry| {
            let index = entry
                .file_name()
                .to_str()?
                .strip_prefix("card")?
                .parse()
                .ok()?;
            let read = |name| {
                let text = fs::read_to_string(entry.path().join(name)).ok()?;
                Some(text.trim().to_owned())
            };
            // The parent of the sound interface is the USB device.
            let vendor = read("device/../idVendor");
            let product = read("device/../idProduct");
            let udev = fs::read_to_string(format!("/run/udev/data/+sound:card{index}"));
            Some(Card {
                index,
                id: read("id")?,
                name: name(index, &names)
                    .or_else(|| read("device/../product"))
                    .unwrap_or_default(),
                bus: udev.ok().and_then(|data| bus(&data)),
                product: vendor.zip(product).map(|(v, p)| format!("{v}:{p}")),
            })
        })
        .collect()
}

/// The list has lines such as " 0 [X18XR18        ]: USB-Audio - X18/XR18".
fn name(index: u32, list: &str) -> Option<String> {
    list.lines().find_map(|line| {
        let (number, rest) = line.split_once('[')?;
        let (_, name) = rest.split_once("]:")?.1.split_once(" - ")?;
        (number.trim().parse() == Ok(index)).then(|| name.trim().into())
    })
}

/// WirePlumber takes the ID of the device, or its path if there is none, and
/// replaces everything that is not allowed in a name.
fn bus(udev: &str) -> Option<String> {
    let value = |key| udev.lines().find_map(|line| line.strip_prefix(key));
    let name = value("E:ID_ID=").or_else(|| value("E:ID_PATH="))?;
    Some(name.replace(
        |c: char| !(c.is_ascii_alphanumeric() || "_-.".contains(c)),
        "_",
    ))
}

/// The card and the PCM number that a device ID means, such as `X18XR18:0`.
pub fn address(id: &str, cards: &[Card]) -> Option<String> {
    let Some(node) = id.strip_prefix(PIPEWIRE) else {
        return alsa(id, cards);
    };
    let node = ["alsa_input.", "alsa_output."]
        .iter()
        .find_map(|prefix| node.strip_prefix(prefix))?;
    let (bus, profile) = node.rsplit_once('.')?;
    let pcm = match profile.strip_prefix("pro-") {
        Some(rest) => rest.rsplit_once('-')?.1.parse().ok()?,
        // The other profiles divide the card in ways that ALSA does not know.
        None if ["analog-", "multichannel-", "mono-", "stereo-"]
            .iter()
            .any(|prefix| profile.starts_with(prefix)) =>
        {
            0u32
        }
        None => return None,
    };
    let mut same = cards.iter().filter(|c| c.bus.as_deref() == Some(bus));
    match (same.next(), same.next()) {
        (Some(card), None) => Some(format!("{}:{pcm}", card.id)),
        _ => None,
    }
}

// ALSA reports the same PCM with both a card index and a card ID.
fn alsa(id: &str, cards: &[Card]) -> Option<String> {
    let (driver, address) = id.split_once(":CARD=")?;
    if !matches!(
        driver,
        "alsa:front" | "alsa:hw" | "alsa:plughw" | "alsa:default" | "alsa:sysdefault"
    ) {
        return None;
    }
    let (card, pcm) = address.split_once(",DEV=").unwrap_or((address, "0"));
    let name = card
        .parse::<u32>()
        .ok()
        .and_then(|n| cards.iter().find(|c| c.index == n));
    Some(format!("{}:{pcm}", name.map_or(card, |c| &c.id)))
}

/// Whether another card of the same kind is there. ALSA numbers such cards in the
/// order in which they were connected, so its names do not tell them apart.
fn twin(address: &str, cards: &[Card]) -> bool {
    let id = address.rsplit_once(':').map_or(address, |(id, _)| id);
    let card = cards.iter().find(|c| c.id == id);
    card.and_then(|c| c.product.as_ref()).is_some_and(|p| {
        let same = cards.iter().filter(|c| c.product.as_ref() == Some(p));
        same.count() > 1
    })
}

/// The name of a phone in PipeWire without the number after it. The number is a new
/// one each time the phone begins to play.
pub fn phone(id: &str) -> Option<&str> {
    let address = id.strip_prefix("pipewire:bluez_input.")?;
    let number = address.find('.').map_or(0, |i| address.len() - i);
    Some(&id[..id.len() - number])
}

/// Phones and AirPlay always give one stereo sound. Two channels of a card can be two
/// microphones.
pub fn stereo(id: &str) -> bool {
    id == "pipewire:airplay" || phone(id).is_some()
}

/// The name under which the settings of the channels are kept. It is the same
/// for both sound systems, if the card is not one of several equal ones.
pub fn key(id: &str, cards: &[Card]) -> String {
    if let Some(phone) = phone(id) {
        return phone.into();
    }
    match address(id, cards) {
        Some(address) if !id.starts_with(PIPEWIRE) || !twin(&address, cards) => address,
        _ => id.into(),
    }
}

/// Finds a saved device among those that are there now.
pub fn find(saved: &str, now: &[&str], cards: &[Card]) -> Match {
    if let Some(i) = now.iter().position(|id| *id == saved) {
        return Match::Found(i);
    }
    if let Some(name) = phone(saved) {
        // The last one is the newest.
        let same = now.iter().rposition(|id| phone(id) == Some(name));
        return same.map_or(Match::Missing, Match::Found);
    }
    let pipewire = saved.starts_with(PIPEWIRE);
    let others: Vec<_> = (0..now.len())
        .filter(|&i| now[i].starts_with(PIPEWIRE) != pipewire)
        .collect();
    let Some(address) = address(saved, cards) else {
        let bus = |c: &&Card| c.bus.as_ref().is_some_and(|b| saved.contains(b.as_str()));
        return if pipewire && !others.is_empty() && cards.iter().filter(bus).count() > 1 {
            Match::Ambiguous
        } else {
            Match::Missing
        };
    };
    if !pipewire && !others.is_empty() && twin(&address, cards) {
        return Match::Ambiguous;
    }
    let mut found: Vec<_> = others
        .into_iter()
        .filter(|&i| self::address(now[i], cards).as_ref() == Some(&address))
        .collect();
    if pipewire {
        // ALSA has several names for one PCM. These do not convert the sound.
        found.sort_by_key(|&i| {
            let plain = ["alsa:front:", "alsa:hw:"];
            plain
                .iter()
                .position(|p| now[i].starts_with(p))
                .unwrap_or(plain.len())
        });
        found.truncate(1);
    }
    match found[..] {
        [] => Match::Missing,
        [i] => Match::Found(i),
        _ => Match::Ambiguous,
    }
}

/// Finds an output by the name that ALSA showed for it, such as
/// `X18/XR18, USB Audio`. Older settings have nothing else.
pub fn find_named(name: &str, now: &[&str], cards: &[Card]) -> Option<usize> {
    let (name, _) = name.split_once(", ")?;
    let mut same = cards.iter().filter(|c| c.name == name);
    let (card, None) = (same.next()?, same.next()) else {
        return None;
    };
    let prefix = format!("{}:", card.id);
    let mut found = (0..now.len()).filter(|&i| {
        now[i].starts_with(PIPEWIRE)
            && address(now[i], cards).is_some_and(|a| a.starts_with(&prefix))
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALSA: &str = "alsa:front:CARD=X18XR18,DEV=0";
    const NODE: &str = "pipewire:alsa_input.usb-BEHRINGER_X18_XR18_0655F86F-00.pro-input-0";

    #[test]
    fn a_phone_returns_under_another_number() {
        let phone = "pipewire:bluez_input.AA_11";
        let now = [
            NODE,
            "pipewire:bluez_input.BB_22.1",
            "pipewire:bluez_input.AA_11.3",
        ];
        for saved in [phone, "pipewire:bluez_input.AA_11.2"] {
            assert_eq!(find(saved, &now, &[]), Match::Found(2));
            assert_eq!(find(saved, &now[..2], &[]), Match::Missing);
            assert_eq!(key(saved, &[]), phone);
        }
    }

    fn card(index: u32, id: &str, name: &str, bus: &str, product: Option<&str>) -> Card {
        Card {
            index,
            id: id.into(),
            name: name.into(),
            bus: Some(bus.into()),
            product: product.map(Into::into),
        }
    }

    fn mixer(index: u32, id: &str, serial: &str) -> Card {
        let bus = format!("usb-BEHRINGER_X18_XR18_{serial}-00");
        card(index, id, "X18/XR18", &bus, Some("1397:00d4"))
    }

    fn box_with(mixers: Vec<Card>) -> Vec<Card> {
        let name = "HD-Audio Generic";
        let mut cards = mixers;
        cards.push(card(8, "Generic", name, "pci-0000_04_00.1", None));
        cards.push(card(9, "Generic_1", name, "pci-0000_04_00.6", None));
        cards
    }

    #[test]
    fn udev_names_the_card_like_wireplumber() {
        let usb = "E:ID_PATH=pci-0000:04:00.3-usb-0:2:1.0\nE:ID_ID=usb-BEHRINGER_X18-00\n";
        assert_eq!(bus(usb).as_deref(), Some("usb-BEHRINGER_X18-00"));
        let internal = "E:ID_PATH_TAG=wrong\nE:ID_PATH=pci-0000:c6:00.6\n";
        assert_eq!(bus(internal).as_deref(), Some("pci-0000_c6_00.6"));
        assert_eq!(bus("V:1\n"), None);
    }

    #[test]
    fn the_kernel_lists_the_names() {
        let list = " 0 [X18XR18        ]: USB-Audio - X18/XR18
                      BEHRINGER X18/XR18 at usb-0000:04:00.3-2, high speed
 1 [Generic        ]: HDA-Intel - HD-Audio Generic
                      HD-Audio Generic at 0xfccc8000 irq 83
";
        assert_eq!(name(0, list).as_deref(), Some("X18/XR18"));
        assert_eq!(name(1, list).as_deref(), Some("HD-Audio Generic"));
        assert_eq!(name(2, list), None);
    }

    #[test]
    fn a_card_is_found_in_the_other_system() {
        let cards = box_with(vec![mixer(0, "X18XR18", "0655F86F")]);
        let internal = "pipewire:alsa_input.pci-0000_04_00.6.analog-stereo";
        assert_eq!(find(ALSA, &[internal, NODE], &cards), Match::Found(1));
        let alsa = [
            "alsa:default:CARD=X18XR18",
            "alsa:hw:CARD=0,DEV=0",
            ALSA,
            "alsa:front:CARD=Generic_1,DEV=0",
        ];
        assert_eq!(find(NODE, &alsa, &cards), Match::Found(2));
        assert_eq!(find(NODE, &alsa[..2], &cards), Match::Found(1));
        assert_eq!(find(internal, &alsa, &cards), Match::Found(3));
        for id in [ALSA, NODE, "alsa:hw:CARD=0,DEV=0"] {
            assert_eq!(key(id, &cards), "X18XR18:0");
        }
    }

    #[test]
    fn another_card_never_takes_the_place() {
        let cards = box_with(vec![]);
        let internal = "pipewire:alsa_input.pci-0000_04_00.6.analog-stereo";
        assert_eq!(find(ALSA, &[internal], &cards), Match::Missing);
        assert_eq!(
            find(NODE, &["alsa:front:CARD=Generic_1,DEV=0"], &cards),
            Match::Missing
        );
        // The same system keeps its own names.
        let other = "alsa:hw:CARD=X18XR18,DEV=0";
        let cards = box_with(vec![mixer(0, "X18XR18", "0655F86F")]);
        assert_eq!(find(ALSA, &[other], &cards), Match::Missing);
        assert_eq!(find("pipewire:airplay", &[ALSA], &cards), Match::Missing);
    }

    #[test]
    fn equal_cards_are_not_mixed_up() {
        let cards = box_with(vec![
            mixer(0, "X18XR18", "0655F86F"),
            mixer(1, "X18XR18_1", "11111111"),
        ]);
        let second = NODE.replace("0655F86F", "11111111");
        let nodes = [NODE, second.as_str()];
        // ALSA counts them in the order in which they were connected.
        assert_eq!(find(ALSA, &nodes, &cards), Match::Ambiguous);
        // PipeWire has the serial number.
        let alsa = [ALSA, "alsa:front:CARD=X18XR18_1,DEV=0"];
        assert_eq!(find(NODE, &alsa, &cards), Match::Found(0));
        assert_eq!(find(&second, &alsa, &cards), Match::Found(1));
        assert_eq!(key(&second, &cards), second);
        assert_eq!(find_named("X18/XR18, USB Audio", &nodes, &cards), None);
        // Some cards have no serial number.
        let cards = box_with(vec![mixer(0, "X18XR18", "1"), mixer(1, "X18XR18_1", "1")]);
        let node = NODE.replace("0655F86F", "1");
        assert_eq!(find(&node, &alsa, &cards), Match::Ambiguous);
    }

    #[test]
    fn an_old_output_name_leads_to_the_card() {
        let cards = box_with(vec![mixer(0, "X18XR18", "0655F86F")]);
        let outputs = [
            "pipewire:alsa_output.pci-0000_04_00.6.analog-stereo",
            "pipewire:alsa_output.usb-BEHRINGER_X18_XR18_0655F86F-00.pro-output-0",
        ];
        assert_eq!(find_named("X18/XR18, USB Audio", &outputs, &cards), Some(1));
        assert_eq!(find_named("HD-Audio Generic, ALC", &outputs, &cards), None);
        assert_eq!(find_named("Visual", &outputs, &cards), None);
    }
}
