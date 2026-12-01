use std::{
    io::Write,
    path::{Path, PathBuf},
};

const FILE: &str = "discord-presence";
const DISABLED: &str = "disabled";
const ENABLED: &str = "enabled";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preference {
    pub enabled: bool,
}

impl Default for Preference {
    fn default() -> Self {
        Self { enabled: true }
    }
}

impl Preference {
    pub fn load() -> Self {
        crate::library::data_dir()
            .ok()
            .map_or_else(Self::default, |dir| Self::read(&dir))
    }

    pub fn read(dir: &Path) -> Self {
        match std::fs::read_to_string(dir.join(FILE)) {
            Ok(value) if value.trim() == DISABLED => Self { enabled: false },
            _ => Self::default(),
        }
    }

    pub fn save(self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        write!(file, "{}", if self.enabled { ENABLED } else { DISABLED })?;
        file.persist(PathBuf::from(dir).join(FILE))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presence_defaults_to_enabled_and_remembers_the_toggle() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        assert_eq!(Preference::read(dir.path()), Preference { enabled: true });
        Preference { enabled: false }.save(dir.path())?;
        assert_eq!(Preference::read(dir.path()), Preference { enabled: false });
        std::fs::write(dir.path().join(FILE), "garbage")?;
        assert_eq!(Preference::read(dir.path()), Preference { enabled: true });
        Preference { enabled: true }.save(dir.path())?;
        assert_eq!(Preference::read(dir.path()), Preference { enabled: true });
        Ok(())
    }
}
