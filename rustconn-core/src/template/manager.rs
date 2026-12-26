//! Template manager for CRUD operations
//!
//! This module provides the `TemplateManager` which handles creating, reading,
//! updating, and deleting connection templates with persistence through `ConfigManager`.

use std::collections::HashMap;

use uuid::Uuid;

use crate::config::ConfigManager;
use crate::config::merge::{SharedBase, shared_base};
use crate::error::{ConfigError, ConfigResult};
use crate::models::{ConnectionTemplate, ProtocolType};

/// Manager for template CRUD operations
///
/// Provides in-memory storage with persistence through `ConfigManager`.
/// Supports protocol filtering and search functionality.
#[derive(Debug)]
pub struct TemplateManager {
    /// In-memory template storage indexed by ID
    templates: HashMap<Uuid, ConnectionTemplate>,
    /// Configuration manager for persistence
    config_manager: ConfigManager,
    /// What this manager last saw on disk, for the merge on save.
    base: SharedBase<ConnectionTemplate>,
}

impl TemplateManager {
    /// Creates a new `TemplateManager` with the given `ConfigManager`
    ///
    /// Loads existing templates from storage.
    ///
    /// # Errors
    ///
    /// Returns an error if loading from storage fails.
    pub fn new(config_manager: ConfigManager) -> ConfigResult<Self> {
        let templates_vec = config_manager.load_templates()?;
        let base = shared_base(templates_vec.clone());
        let templates = templates_vec.into_iter().map(|t| (t.id, t)).collect();
        Ok(Self {
            templates,
            config_manager,
            base,
        })
    }

    /// Creates a new `TemplateManager` with empty storage (for testing)
    #[cfg(test)]
    #[must_use]
    pub fn new_empty(config_manager: ConfigManager) -> Self {
        Self {
            templates: HashMap::new(),
            config_manager,
            base: shared_base(Vec::new()),
        }
    }

    // ========== Template CRUD Operations ==========

    /// Creates a new template and persists it
    ///
    /// # Errors
    ///
    /// Returns an error if validation fails or persistence fails.
    pub fn create_template(&mut self, template: ConnectionTemplate) -> ConfigResult<Uuid> {
        ConfigManager::validate_template(&template)?;
        let id = template.id;
        self.templates.insert(id, template);
        self.persist_templates()?;
        Ok(id)
    }

    /// Updates an existing template
    ///
    /// Preserves the original ID and creation timestamp.
    ///
    /// # Errors
    ///
    /// Returns an error if the template doesn't exist, validation fails,
    /// or persistence fails.
    pub fn update_template(
        &mut self,
        id: Uuid,
        mut updated: ConnectionTemplate,
    ) -> ConfigResult<()> {
        updated.touch();
        self.update_template_from_sync(id, updated)
    }

    /// [`Self::update_template`] for a version that Simple Sync brought: it keeps
    /// the `updated_at` of the device that made the change.
    ///
    /// # Errors
    ///
    /// Same as [`Self::update_template`].
    pub fn update_template_from_sync(
        &mut self,
        id: Uuid,
        mut updated: ConnectionTemplate,
    ) -> ConfigResult<()> {
        if !self.templates.contains_key(&id) {
            return Err(ConfigError::Validation {
                field: "id".to_string(),
                reason: format!("Template with ID {id} not found"),
            });
        }

        updated.id = id;
        if let Some(existing) = self.templates.get(&id) {
            updated.created_at = existing.created_at;
        }

        ConfigManager::validate_template(&updated)?;
        self.templates.insert(id, updated);
        self.persist_templates()?;
        Ok(())
    }

    /// Deletes a template by ID
    ///
    /// # Errors
    ///
    /// Returns an error if the template doesn't exist or persistence fails.
    pub fn delete_template(&mut self, id: Uuid) -> ConfigResult<()> {
        if self.templates.remove(&id).is_none() {
            return Err(ConfigError::Validation {
                field: "id".to_string(),
                reason: format!("Template with ID {id} not found"),
            });
        }
        self.persist_templates()?;
        Ok(())
    }

    /// Gets a template by ID
    #[must_use]
    pub fn get_template(&self, id: Uuid) -> Option<&ConnectionTemplate> {
        self.templates.get(&id)
    }

    /// Lists all templates
    #[must_use]
    pub fn list_templates(&self) -> Vec<&ConnectionTemplate> {
        self.templates.values().collect()
    }

    /// Returns the total number of templates
    #[must_use]
    pub fn template_count(&self) -> usize {
        self.templates.len()
    }

    // ========== Protocol Filtering ==========

    /// Gets all templates for a specific protocol
    #[must_use]
    pub fn get_by_protocol(&self, protocol: ProtocolType) -> Vec<&ConnectionTemplate> {
        self.templates
            .values()
            .filter(|t| t.protocol == protocol)
            .collect()
    }

    /// Gets all unique protocol types across all templates
    #[must_use]
    pub fn get_all_protocols(&self) -> Vec<ProtocolType> {
        let mut protocols: Vec<ProtocolType> = self
            .templates
            .values()
            .map(|t| t.protocol)
            .collect::<std::collections::HashSet<_>>()
            .into_iter()
            .collect();
        protocols.sort_by_key(|p| p.as_str().to_string());
        protocols
    }

    // ========== Search ==========

    /// Searches templates by query string
    ///
    /// Matches against name, description, host, and tags.
    /// Case-insensitive matching.
    #[must_use]
    pub fn search(&self, query: &str) -> Vec<&ConnectionTemplate> {
        let query_lower = query.to_lowercase();
        self.templates
            .values()
            .filter(|t| {
                if t.name.to_lowercase().contains(&query_lower) {
                    return true;
                }
                if let Some(ref desc) = t.description
                    && desc.to_lowercase().contains(&query_lower)
                {
                    return true;
                }
                if t.host.to_lowercase().contains(&query_lower) {
                    return true;
                }
                if t.tags
                    .iter()
                    .any(|tag| tag.to_lowercase().contains(&query_lower))
                {
                    return true;
                }
                false
            })
            .collect()
    }

    /// Finds a template by name (case-insensitive)
    ///
    /// Returns `None` if no match or multiple matches found.
    #[must_use]
    pub fn find_by_name(&self, name: &str) -> Option<&ConnectionTemplate> {
        let matches: Vec<_> = self
            .templates
            .values()
            .filter(|t| t.name.eq_ignore_ascii_case(name))
            .collect();
        if matches.len() == 1 {
            Some(matches[0])
        } else {
            None
        }
    }

    // ========== Import / Export ==========

    /// Imports templates, skipping duplicates by name+protocol
    ///
    /// Returns the number of templates actually imported.
    ///
    /// # Errors
    ///
    /// Returns an error if validation or persistence fails.
    pub fn import_templates(&mut self, templates: Vec<ConnectionTemplate>) -> ConfigResult<usize> {
        let mut imported = 0usize;
        for template in templates {
            let is_duplicate = self.templates.values().any(|existing| {
                existing.name == template.name && existing.protocol == template.protocol
            });
            if is_duplicate {
                continue;
            }
            ConfigManager::validate_template(&template)?;
            self.templates.insert(template.id, template);
            imported += 1;
        }
        if imported > 0 {
            self.persist_templates()?;
        }
        Ok(imported)
    }

    /// Exports all templates as a vector (for serialization)
    #[must_use]
    pub fn export_templates(&self) -> Vec<ConnectionTemplate> {
        self.templates.values().cloned().collect()
    }

    // ========== Persistence ==========

    /// Persists all templates to storage
    ///
    /// Merged with the file (see [`ConfigManager::save_templates_merged`]), so a
    /// template another process wrote since this one loaded is kept and taken in.
    fn persist_templates(&mut self) -> ConfigResult<()> {
        let mine: Vec<ConnectionTemplate> = self.templates.values().cloned().collect();
        let merged = self
            .config_manager
            .save_templates_merged(&self.base, || Some(mine))?;
        if let Some(merged) = merged {
            self.templates = merged.into_iter().map(|t| (t.id, t)).collect();
        }
        Ok(())
    }

    /// Reloads templates from storage
    ///
    /// # Errors
    ///
    /// Returns an error if loading fails.
    pub fn reload(&mut self) -> ConfigResult<()> {
        let templates_vec = self.config_manager.load_templates()?;
        self.base = shared_base(templates_vec.clone());
        self.templates = templates_vec.into_iter().map(|t| (t.id, t)).collect();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::models::ConnectionTemplate;

    fn create_test_manager() -> (TemplateManager, TempDir) {
        let temp_dir = TempDir::new().unwrap();
        let config_manager = ConfigManager::with_config_dir(temp_dir.path().to_path_buf());
        let manager = TemplateManager::new_empty(config_manager);
        (manager, temp_dir)
    }

    #[test]
    fn test_create_template() {
        let (mut manager, _temp) = create_test_manager();
        let template = ConnectionTemplate::new_ssh("SSH Server".to_string());
        let id = manager.create_template(template).unwrap();
        assert_eq!(manager.template_count(), 1);
        let t = manager.get_template(id).unwrap();
        assert_eq!(t.name, "SSH Server");
    }

    #[test]
    fn test_update_template() {
        let (mut manager, _temp) = create_test_manager();
        let template = ConnectionTemplate::new_ssh("SSH".to_string());
        let id = manager.create_template(template).unwrap();

        let mut updated = manager.get_template(id).unwrap().clone();
        updated.name = "SSH Updated".to_string();
        manager.update_template(id, updated).unwrap();

        let t = manager.get_template(id).unwrap();
        assert_eq!(t.name, "SSH Updated");
    }

    #[test]
    fn a_synced_template_keeps_the_time_of_the_device_that_changed_it() {
        let (mut manager, _temp) = create_test_manager();
        let id = manager
            .create_template(ConnectionTemplate::new_ssh("SSH".to_string()))
            .unwrap();
        let remote_time = chrono::Utc::now() - chrono::Duration::days(3);

        let mut synced = manager.get_template(id).unwrap().clone();
        synced.name = "From the other device".to_string();
        synced.updated_at = remote_time;
        manager.update_template_from_sync(id, synced).unwrap();
        let kept = manager.get_template(id).unwrap();
        assert_eq!(kept.name, "From the other device");
        assert_eq!(kept.updated_at, remote_time);

        // A local edit still stamps the current time.
        let mut local = kept.clone();
        local.updated_at = remote_time;
        manager.update_template(id, local).unwrap();
        assert!(manager.get_template(id).unwrap().updated_at > remote_time);
    }

    #[test]
    fn test_delete_template() {
        let (mut manager, _temp) = create_test_manager();
        let template = ConnectionTemplate::new_ssh("SSH".to_string());
        let id = manager.create_template(template).unwrap();
        assert_eq!(manager.template_count(), 1);
        manager.delete_template(id).unwrap();
        assert_eq!(manager.template_count(), 0);
    }

    #[test]
    fn test_get_by_protocol() {
        let (mut manager, _temp) = create_test_manager();
        manager
            .create_template(ConnectionTemplate::new_ssh("SSH 1".to_string()))
            .unwrap();
        manager
            .create_template(ConnectionTemplate::new_ssh("SSH 2".to_string()))
            .unwrap();
        manager
            .create_template(ConnectionTemplate::new_rdp("RDP 1".to_string()))
            .unwrap();

        assert_eq!(manager.get_by_protocol(ProtocolType::Ssh).len(), 2);
        assert_eq!(manager.get_by_protocol(ProtocolType::Rdp).len(), 1);
        assert_eq!(manager.get_by_protocol(ProtocolType::Vnc).len(), 0);
    }

    #[test]
    fn test_search() {
        let (mut manager, _temp) = create_test_manager();
        manager
            .create_template(
                ConnectionTemplate::new_ssh("Production SSH".to_string())
                    .with_host("prod.example.com"),
            )
            .unwrap();
        manager
            .create_template(ConnectionTemplate::new_rdp("Dev RDP".to_string()))
            .unwrap();

        assert_eq!(manager.search("prod").len(), 1);
        assert_eq!(manager.search("example").len(), 1);
        assert_eq!(manager.search("dev").len(), 1);
        assert_eq!(manager.search("nonexistent").len(), 0);
    }

    #[test]
    fn test_find_by_name() {
        let (mut manager, _temp) = create_test_manager();
        manager
            .create_template(ConnectionTemplate::new_ssh("My SSH".to_string()))
            .unwrap();

        assert!(manager.find_by_name("my ssh").is_some());
        assert!(manager.find_by_name("MY SSH").is_some());
        assert!(manager.find_by_name("nonexistent").is_none());
    }

    #[test]
    fn test_import_skips_duplicates() {
        let (mut manager, _temp) = create_test_manager();
        manager
            .create_template(ConnectionTemplate::new_ssh("SSH Server".to_string()))
            .unwrap();

        let imports = vec![
            ConnectionTemplate::new_ssh("SSH Server".to_string()), // duplicate
            ConnectionTemplate::new_rdp("RDP Server".to_string()), // new
        ];
        let count = manager.import_templates(imports).unwrap();
        assert_eq!(count, 1);
        assert_eq!(manager.template_count(), 2);
    }

    #[test]
    fn test_export_templates() {
        let (mut manager, _temp) = create_test_manager();
        manager
            .create_template(ConnectionTemplate::new_ssh("SSH".to_string()))
            .unwrap();
        manager
            .create_template(ConnectionTemplate::new_rdp("RDP".to_string()))
            .unwrap();

        let exported = manager.export_templates();
        assert_eq!(exported.len(), 2);
    }

    #[test]
    fn test_get_all_protocols() {
        let (mut manager, _temp) = create_test_manager();
        manager
            .create_template(ConnectionTemplate::new_ssh("SSH".to_string()))
            .unwrap();
        manager
            .create_template(ConnectionTemplate::new_rdp("RDP".to_string()))
            .unwrap();
        manager
            .create_template(ConnectionTemplate::new_ssh("SSH 2".to_string()))
            .unwrap();

        let protocols = manager.get_all_protocols();
        assert_eq!(protocols.len(), 2);
    }

    // ---- Two writers on one directory (the GUI and `rustconn-cli`) ----

    fn two_writers(dir: &TempDir) -> (TemplateManager, TemplateManager) {
        let open = || {
            TemplateManager::new(ConfigManager::with_config_dir(dir.path().to_path_buf())).unwrap()
        };
        (open(), open())
    }

    fn on_disk(dir: &TempDir) -> Vec<String> {
        let mut names: Vec<String> = ConfigManager::with_config_dir(dir.path().to_path_buf())
            .load_templates()
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect();
        names.sort();
        names
    }

    fn stale_save_keeps_both_additions(encrypt: bool) {
        let dir = TempDir::new().unwrap();
        if encrypt {
            ConfigManager::with_config_dir(dir.path().to_path_buf())
                .set_app_lock(
                    &secrecy::SecretString::from("password one".to_string()),
                    5,
                    true,
                    true,
                )
                .unwrap();
        }
        let (mut gui, mut cli) = two_writers(&dir);
        cli.create_template(ConnectionTemplate::new_ssh("from-cli".into()))
            .unwrap();
        gui.create_template(ConnectionTemplate::new_ssh("from-gui".into()))
            .unwrap();
        assert_eq!(on_disk(&dir), ["from-cli", "from-gui"]);
        assert_eq!(gui.template_count(), 2);
        if encrypt {
            let raw = std::fs::read_to_string(dir.path().join("templates.toml")).unwrap();
            assert!(raw.starts_with("RUSTCONN-ENCRYPTED-"), "{raw}");
        }
    }

    #[test]
    fn add_and_add_from_two_writers_both_survive() {
        stale_save_keeps_both_additions(false);
    }

    #[test]
    fn add_and_add_from_two_writers_both_survive_encrypted() {
        stale_save_keeps_both_additions(true);
    }

    #[test]
    fn edit_and_edit_of_one_template_keeps_the_newer() {
        let dir = TempDir::new().unwrap();
        let (mut seed, _) = two_writers(&dir);
        let id = seed
            .create_template(ConnectionTemplate::new_ssh("t".into()))
            .unwrap();
        let (mut gui, mut cli) = two_writers(&dir);

        let mut edit = cli.get_template(id).unwrap().clone();
        edit.name = "t-cli".into();
        cli.update_template(id, edit).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let mut edit = gui.get_template(id).unwrap().clone();
        edit.name = "t-gui".into();
        gui.update_template(id, edit).unwrap();

        assert_eq!(on_disk(&dir), ["t-gui"]);
    }

    #[test]
    fn an_edit_on_the_other_side_is_not_undone_by_a_stale_save() {
        let dir = TempDir::new().unwrap();
        let (mut seed, _) = two_writers(&dir);
        let id = seed
            .create_template(ConnectionTemplate::new_ssh("t".into()))
            .unwrap();
        let (mut gui, mut cli) = two_writers(&dir);

        let mut edit = cli.get_template(id).unwrap().clone();
        edit.name = "t-cli".into();
        cli.update_template(id, edit).unwrap();
        gui.create_template(ConnectionTemplate::new_ssh("other".into()))
            .unwrap();

        assert_eq!(gui.get_template(id).unwrap().name, "t-cli");
        assert_eq!(on_disk(&dir), ["other", "t-cli"]);
    }

    #[test]
    fn delete_here_beats_an_edit_there_and_edit_here_beats_a_delete_there() {
        let dir = TempDir::new().unwrap();
        let (mut seed, _) = two_writers(&dir);
        let id = seed
            .create_template(ConnectionTemplate::new_ssh("s".into()))
            .unwrap();
        let (mut gui, mut cli) = two_writers(&dir);
        let mut edit = cli.get_template(id).unwrap().clone();
        edit.name = "edited".into();
        cli.update_template(id, edit).unwrap();
        gui.delete_template(id).unwrap();
        assert!(on_disk(&dir).is_empty());

        let (mut seed, _) = two_writers(&dir);
        let id = seed
            .create_template(ConnectionTemplate::new_ssh("t".into()))
            .unwrap();
        let (mut gui, mut cli) = two_writers(&dir);
        gui.delete_template(id).unwrap();
        let mut edit = cli.get_template(id).unwrap().clone();
        edit.name = "edited".into();
        cli.update_template(id, edit).unwrap();
        assert_eq!(on_disk(&dir), ["edited"]);
    }

    #[test]
    fn a_template_adopted_from_the_other_side_can_be_deleted() {
        let dir = TempDir::new().unwrap();
        let (mut gui, mut cli) = two_writers(&dir);
        let id = cli
            .create_template(ConnectionTemplate::new_ssh("c".into()))
            .unwrap();
        gui.create_template(ConnectionTemplate::new_ssh("g".into()))
            .unwrap();
        gui.delete_template(id).unwrap();
        assert_eq!(on_disk(&dir), ["g"]);
    }

    #[test]
    fn concurrent_writers_lose_nothing() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().to_path_buf();
        let handles: Vec<_> = (0..4)
            .map(|writer| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let mut manager =
                        TemplateManager::new(ConfigManager::with_config_dir(path)).unwrap();
                    for n in 0..5 {
                        manager
                            .create_template(ConnectionTemplate::new_ssh(format!("w{writer}-{n}")))
                            .unwrap();
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(on_disk(&dir).len(), 20);
    }
}
