use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub version: String,
    pub sha256: String,
    pub url: Option<String>,
    pub installed: bool,
}

impl Release {
    pub fn filename(&self) -> &'static str {
        filename(self.installed)
    }
}

// Keep private staging paths independent of remote input. These names also
// identify public release assets published before 1.0.14.
pub fn filename(installed: bool) -> &'static str {
    if installed {
        "PomDesk-Setup-x64.exe"
    } else {
        "PomDesk-Windows-Portable-x64.zip"
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageInfo {
    pub version: String,
    pub sha256: String,
}
