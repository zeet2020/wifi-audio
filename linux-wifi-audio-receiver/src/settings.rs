//! What the listener can change, and keeping it across restarts.

use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub name: String,
    /// ALSA device.
    pub speaker: String,
    pub volume: i32, // percent
    pub channel: i32,
    pub eq: [i32; 5],
    /// The last equalizer curve that is not a preset.
    pub custom: [i32; 5],
    pub buffer_ms: i32,
}

impl Settings {
    pub fn load(file: &Path, name: String) -> Self {
        let mut settings = Settings {
            name,
            speaker: "default".into(),
            volume: 100,
            channel: 0,
            eq: [0; 5],
            custom: [0; 5],
            buffer_ms: 60,
        };
        for line in std::fs::read_to_string(file).unwrap_or_default().lines() {
            if line.split_once('=').and_then(|(key, value)| settings.set(key, value)).is_none() {
                eprintln!("wifi-audio-receiver: ignoring setting {line:?}");
            }
        }
        settings
    }

    /// A Raspberry Pi is often switched off without warning, so the old file stays until the new one is complete.
    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        let list = |values: [i32; 5]| values.map(|v| v.to_string()).join(",");
        let text = format!(
            "name={}\nspeaker={}\nvolume={}\nchannel={}\neq={}\ncustom={}\nbuffer={}\n",
            self.name, self.speaker, self.volume, self.channel, list(self.eq), list(self.custom), self.buffer_ms
        );
        let new = file.with_extension("new");
        std::fs::create_dir_all(file.parent().unwrap_or(Path::new(".")))?;
        std::fs::write(&new, text)?;
        std::fs::File::open(&new)?.sync_all()?;
        std::fs::rename(new, file)
    }

    /// Anyone on the network can call this. None: no such setting, or not a valid value for it.
    pub fn set(&mut self, key: &str, value: &str) -> Option<()> {
        let number = |min: i32, max: i32| value.parse().ok().filter(|n| (min..=max).contains(n));
        let curve = || {
            let values: Vec<i32> = value.split(',').map(|v| v.parse().ok().filter(|db| (-12..=12).contains(db))).collect::<Option<_>>()?;
            values.try_into().ok()
        };
        match key {
            // 63 bytes is the limit for a name on the network.
            "name" if !value.trim().is_empty() && value.len() <= 63 && !value.contains(char::is_control) => {
                self.name = value.trim().into();
            }
            // Only plain devices: other ALSA names can make aplay write files.
            "speaker" if value == "default" || value.strip_prefix("plughw:CARD=").is_some_and(|rest| {
                rest.chars().all(|c| c.is_ascii_alphanumeric() || "_-,=".contains(c))
            }) => self.speaker = value.into(),
            "volume" => self.volume = number(0, 100)?,
            "channel" => self.channel = number(0, 2)?,
            "eq" => self.eq = curve()?,
            "custom" => self.custom = curve()?,
            "buffer" => self.buffer_ms = number(20, 300)?,
            _ => return None,
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_and_checked() {
        let file = std::env::temp_dir().join(format!("wifi-audio-receiver-test-{}/settings", std::process::id()));
        let mut s = Settings::load(&file, "pi".into());
        for (key, value) in [
            ("name", " Küche = \"links\" "), ("speaker", "plughw:CARD=Headphones,DEV=0"), ("volume", "40"),
            ("channel", "2"), ("eq", "6,4,0,0,-12"), ("custom", "1,2,3,4,5"), ("buffer", "300"),
        ] {
            assert!(s.set(key, value).is_some(), "{key}={value}");
        }
        assert_eq!(s.name, "Küche = \"links\"");
        s.save(&file).unwrap();
        assert_eq!(Settings::load(&file, "other".into()), s);
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();

        let before = s.clone();
        for (key, value) in [
            ("name", ""), ("name", "a\nvolume=1"), ("name", &"x".repeat(64)), ("speaker", "file:/etc/x,raw"), ("speaker", ""),
            ("speaker", "plughw:CARD=a b"), ("volume", "101"), ("volume", "-1"), ("volume", "x"), ("channel", "3"),
            ("eq", "1,2,3,4"), ("eq", "1,2,3,4,13"), ("eq", "1,2,3,4,5,6"), ("buffer", "0"), ("nonsense", "1"),
        ] {
            assert!(s.set(key, value).is_none(), "{key}={value}");
        }
        assert_eq!(s, before);
    }
}
