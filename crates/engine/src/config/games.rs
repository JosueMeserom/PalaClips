use serde::{Deserialize, Serialize};

use crate::error::{EngineError, Result};

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GameSettings {
    pub always: Vec<String>,
    pub ignored: Vec<String>,
}

impl GameSettings {
    pub fn is_always(&self, exe_name: &str) -> bool {
        lists(&self.always, exe_name)
    }

    pub fn is_ignored(&self, exe_name: &str) -> bool {
        lists(&self.ignored, exe_name)
    }

    pub(super) fn validate(&self) -> Result<()> {
        let mut seen = std::collections::HashSet::new();
        for exe_name in self.always.iter().chain(&self.ignored) {
            if exe_name.trim().is_empty() {
                return Err(EngineError::InvalidConfig(
                    "le nom d'une appli de la détection des jeux ne peut pas être vide".into(),
                ));
            }
            if !seen.insert(exe_name.to_lowercase()) {
                return Err(EngineError::InvalidConfig(format!(
                    "l'application {exe_name} est deux fois dans la détection des jeux"
                )));
            }
        }
        Ok(())
    }
}

fn lists(exe_names: &[String], exe_name: &str) -> bool {
    let exe_name = exe_name.to_lowercase();
    exe_names
        .iter()
        .any(|listed| listed.to_lowercase() == exe_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn games(always: &[&str], ignored: &[&str]) -> GameSettings {
        GameSettings {
            always: always.iter().map(|exe| exe.to_string()).collect(),
            ignored: ignored.iter().map(|exe| exe.to_string()).collect(),
        }
    }

    #[test]
    fn an_app_is_listed_once_in_the_game_detection() {
        games(&["DeltaForceClient-Win64-Shipping.exe"], &["Tools3000.exe"])
            .validate()
            .expect("one app in each list");
        assert!(games(&["cs2.exe", "CS2.EXE"], &[]).validate().is_err());
        assert!(games(&["cs2.exe"], &["CS2.exe"]).validate().is_err());
        assert!(games(&[], &[" "]).validate().is_err());
    }

    #[test]
    fn a_listed_app_is_found_in_any_case_accents_included() {
        let games = games(&["épée.exe"], &["tools3000.exe"]);
        assert!(games.is_always("ÉPÉE.exe"));
        assert!(games.is_ignored("Tools3000.exe"));
        assert!(!games.is_always("Tools3000.exe"));
    }
}
