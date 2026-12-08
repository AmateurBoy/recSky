//! `settings.json` in `$XDG_CONFIG_HOME/recsky/` (or `~/.config/recsky/`): what to record, from which
//! devices and where. Unknown fields are kept, so a newer version's settings survive an older one.

use recsky_recorder::{default_root, TrackPlan};
use recsky_transcribe::{Device, Language};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub const SETTINGS_FILE: &str = "settings.json";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// The recordings root; `None` is `$RECSKY_ROOT` or `~/Recordings`.
    pub root: Option<PathBuf>,
    /// Record what the computer plays.
    pub system: bool,
    /// Record the microphone.
    pub microphone: bool,
    /// Output whose monitor to record; `None` follows the default output.
    pub sink: Option<String>,
    /// Input to record; `None` follows the default input.
    pub mic: Option<String>,
    pub transcription: TranscriptionSettings,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TranscriptionSettings {
    /// Transcribe every recording after Stop, and recordings repaired after a crash.
    pub auto: bool,
    pub language: Language,
    pub device: Device,
    /// A model id (`recsky_transcribe::models::MODELS`); `None` takes the best for the device.
    pub model: Option<String>,
}

impl Default for TranscriptionSettings {
    fn default() -> Self {
        Self {
            auto: true,
            language: Language::Auto,
            device: Device::Auto,
            model: None,
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            root: None,
            system: true,
            microphone: true,
            sink: None,
            mic: None,
            transcription: TranscriptionSettings::default(),
            extra: Map::new(),
        }
    }
}

impl Settings {
    /// The folder recordings go to.
    pub fn root(&self) -> PathBuf {
        self.root
            .clone()
            .or_else(default_root)
            .unwrap_or_else(|| PathBuf::from("Recordings"))
    }

    /// The tracks of the chosen mode: system audio only, microphone only, or both.
    pub fn track_plans(&self) -> Result<Vec<TrackPlan>, String> {
        let mut plans = Vec::new();
        if self.system {
            plans.push(TrackPlan::system(non_empty(&self.sink)));
        }
        if self.microphone {
            plans.push(TrackPlan::microphone(non_empty(&self.mic)));
        }
        if plans.is_empty() {
            return Err("Nothing to record: turn on system audio or the microphone".into());
        }
        Ok(plans)
    }
}

fn non_empty(s: &Option<String>) -> Option<String> {
    s.as_ref().filter(|s| !s.trim().is_empty()).cloned()
}

/// `$XDG_CONFIG_HOME/recsky`, else `~/.config/recsky`.
pub fn config_dir() -> PathBuf {
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(x).join("recsky");
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(".config").join("recsky")
}

/// Reads the settings; a missing file gives the defaults. A file that does not parse is moved
/// aside to `settings.json.broken` and the defaults are used, with the reason returned.
pub fn load(dir: &Path) -> (Settings, Option<String>) {
    let path = dir.join(SETTINGS_FILE);
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return (Settings::default(), None),
        Err(e) => {
            return (
                Settings::default(),
                Some(format!("{}: {e}", path.display())),
            )
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(s) => (s, None),
        Err(e) => {
            let broken = dir.join(format!("{SETTINGS_FILE}.broken"));
            let _ = fs::rename(&path, &broken);
            (
                Settings::default(),
                Some(format!(
                    "{} did not parse ({e}); moved to {} and started from defaults",
                    path.display(),
                    broken.display()
                )),
            )
        }
    }
}

/// Writes the settings atomically: a temporary file, fsync, rename.
pub fn save(dir: &Path, s: &Settings) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{SETTINGS_FILE}.tmp"));
    let mut f = File::create(&tmp)?;
    f.write_all(&serde_json::to_vec_pretty(s).map_err(io::Error::other)?)?;
    f.write_all(b"\n")?;
    f.sync_all()?;
    fs::rename(&tmp, dir.join(SETTINGS_FILE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use recsky_capture::Source;
    use recsky_recorder::TrackKind;

    #[test]
    fn missing_file_gives_defaults() {
        let d = tempfile::tempdir().unwrap();
        let (s, err) = load(d.path());
        assert_eq!(s, Settings::default());
        assert!(err.is_none());
        assert!(s.system && s.microphone);
    }

    #[test]
    fn round_trip_keeps_unknown_fields() {
        let d = tempfile::tempdir().unwrap();
        fs::write(
            d.path().join(SETTINGS_FILE),
            r#"{"root":"/tmp/x","system":false,"mic":"usb","whisperModel":"large-v3-turbo"}"#,
        )
        .unwrap();
        let (s, err) = load(d.path());
        assert!(err.is_none());
        assert_eq!(s.root.as_deref(), Some(Path::new("/tmp/x")));
        assert!(!s.system);
        assert!(s.microphone, "a missing field takes its default");
        assert_eq!(s.mic.as_deref(), Some("usb"));
        save(d.path(), &s).unwrap();
        let v: Value =
            serde_json::from_slice(&fs::read(d.path().join(SETTINGS_FILE)).unwrap()).unwrap();
        assert_eq!(v["whisperModel"], "large-v3-turbo");
        assert_eq!(v["mic"], "usb");
        assert_eq!(v["transcription"]["auto"], true);
        assert_eq!(v["transcription"]["language"], "auto");
    }

    #[test]
    fn transcription_settings_fill_in_defaults() {
        let d = tempfile::tempdir().unwrap();
        fs::write(
            d.path().join(SETTINGS_FILE),
            r#"{"transcription":{"language":"ru","model":"small"}}"#,
        )
        .unwrap();
        let (s, err) = load(d.path());
        assert!(err.is_none());
        let t = &s.transcription;
        assert!(t.auto);
        assert_eq!(t.language, Language::Ru);
        assert_eq!(t.device, Device::Auto);
        assert_eq!(t.model.as_deref(), Some("small"));
    }

    #[test]
    fn broken_file_is_moved_aside() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join(SETTINGS_FILE), b"{not json").unwrap();
        let (s, err) = load(d.path());
        assert_eq!(s, Settings::default());
        assert!(err.unwrap().contains("did not parse"));
        assert!(d.path().join("settings.json.broken").exists());
        assert!(!d.path().join(SETTINGS_FILE).exists());
    }

    #[test]
    fn modes_give_their_tracks() {
        let mut s = Settings::default();
        let both = s.track_plans().unwrap();
        assert_eq!(
            both.iter().map(|t| t.kind).collect::<Vec<_>>(),
            [TrackKind::System, TrackKind::Microphone]
        );
        assert_eq!(both[0].source, Source::SystemMonitor { sink: None });

        s.microphone = false;
        s.sink = Some("alsa_output.x".into());
        let sys = s.track_plans().unwrap();
        assert_eq!(sys.len(), 1);
        assert_eq!(
            sys[0].source,
            Source::SystemMonitor {
                sink: Some("alsa_output.x".into())
            }
        );

        s.system = false;
        s.microphone = true;
        s.mic = Some("  ".into());
        let mic = s.track_plans().unwrap();
        assert_eq!(
            mic[0].source,
            Source::Input { source: None },
            "blank is default"
        );

        s.microphone = false;
        assert!(s.track_plans().is_err());
    }

    #[test]
    fn explicit_root_wins() {
        let s = Settings {
            root: Some("/data/rec".into()),
            ..Settings::default()
        };
        assert_eq!(s.root(), Path::new("/data/rec"));
    }
}
