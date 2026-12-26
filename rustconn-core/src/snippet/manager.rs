//! Snippet manager for CRUD operations
//!
//! This module provides the `SnippetManager` which handles creating, reading,
//! updating, and deleting command snippets with persistence through `ConfigManager`.

use std::collections::HashMap;

use uuid::Uuid;

use crate::config::ConfigManager;
use crate::config::merge::{SharedBase, shared_base};
use crate::error::{ConfigError, ConfigResult};
use crate::models::{Snippet, SnippetSort, SnippetVariable};
use crate::variables::VARIABLE_REGEX;

/// Manager for snippet CRUD operations
///
/// Provides in-memory storage with persistence through `ConfigManager`.
/// Supports category/tag organization and search functionality.
#[derive(Debug)]
pub struct SnippetManager {
    /// In-memory snippet storage indexed by ID
    snippets: HashMap<Uuid, Snippet>,
    /// Configuration manager for persistence
    config_manager: ConfigManager,
    /// What this manager last saw on disk, for the merge on save.
    base: SharedBase<Snippet>,
}

impl SnippetManager {
    /// Creates a new `SnippetManager` with the given `ConfigManager`
    ///
    /// Loads existing snippets from storage.
    ///
    /// # Errors
    ///
    /// Returns an error if loading from storage fails.
    pub fn new(config_manager: ConfigManager) -> ConfigResult<Self> {
        let snippets_vec = config_manager.load_snippets()?;

        let base = shared_base(snippets_vec.clone());
        let snippets = snippets_vec.into_iter().map(|s| (s.id, s)).collect();

        Ok(Self {
            snippets,
            config_manager,
            base,
        })
    }

    /// Creates a new `SnippetManager` with empty storage (for testing)
    #[cfg(test)]
    #[must_use]
    pub fn new_empty(config_manager: ConfigManager) -> Self {
        Self {
            snippets: HashMap::new(),
            config_manager,
            base: shared_base(Vec::new()),
        }
    }

    // ========== Snippet CRUD Operations ==========

    /// Creates a new snippet and persists it
    ///
    /// # Arguments
    ///
    /// * `name` - Human-readable name for the snippet
    /// * `command` - Command template (may contain ${variable} placeholders)
    ///
    /// # Returns
    ///
    /// The UUID of the newly created snippet
    ///
    /// # Errors
    ///
    /// Returns an error if validation fails or persistence fails.
    pub fn create_snippet(&mut self, name: String, command: String) -> ConfigResult<Uuid> {
        let snippet = Snippet::new(name, command);
        ConfigManager::validate_snippet(&snippet)?;

        let id = snippet.id;
        self.snippets.insert(id, snippet);
        self.persist_snippets()?;

        Ok(id)
    }

    /// Creates a snippet from an existing Snippet object
    ///
    /// Useful for importing snippets or restoring from backup.
    ///
    /// # Errors
    ///
    /// Returns an error if validation fails or persistence fails.
    pub fn create_snippet_from(&mut self, snippet: Snippet) -> ConfigResult<Uuid> {
        ConfigManager::validate_snippet(&snippet)?;

        let id = snippet.id;
        self.snippets.insert(id, snippet);
        self.persist_snippets()?;

        Ok(id)
    }

    /// Updates an existing snippet
    ///
    /// Preserves the original ID.
    ///
    /// # Errors
    ///
    /// Returns an error if the snippet doesn't exist, validation fails,
    /// or persistence fails.
    pub fn update_snippet(&mut self, id: Uuid, mut updated: Snippet) -> ConfigResult<()> {
        updated.updated_at = chrono::Utc::now();
        self.update_snippet_from_sync(id, updated)
    }

    /// [`Self::update_snippet`] for a version that Simple Sync brought: it keeps
    /// the `updated_at` of the device that made the change.
    ///
    /// # Errors
    ///
    /// Same as [`Self::update_snippet`].
    pub fn update_snippet_from_sync(&mut self, id: Uuid, mut updated: Snippet) -> ConfigResult<()> {
        if !self.snippets.contains_key(&id) {
            return Err(ConfigError::Validation {
                field: "id".to_string(),
                reason: format!("Snippet with ID {id} not found"),
            });
        }

        // Preserve original ID
        updated.id = id;

        // Preserve original creation timestamp
        if let Some(existing) = self.snippets.get(&id) {
            updated.created_at = existing.created_at;
        }

        ConfigManager::validate_snippet(&updated)?;

        self.snippets.insert(id, updated);
        self.persist_snippets()?;

        Ok(())
    }

    /// Deletes a snippet by ID
    ///
    /// # Errors
    ///
    /// Returns an error if the snippet doesn't exist or persistence fails.
    pub fn delete_snippet(&mut self, id: Uuid) -> ConfigResult<()> {
        if self.snippets.remove(&id).is_none() {
            return Err(ConfigError::Validation {
                field: "id".to_string(),
                reason: format!("Snippet with ID {id} not found"),
            });
        }

        self.persist_snippets()?;
        Ok(())
    }

    /// Gets a snippet by ID
    #[must_use]
    pub fn get_snippet(&self, id: Uuid) -> Option<&Snippet> {
        self.snippets.get(&id)
    }

    /// Gets a mutable reference to a snippet by ID
    pub fn get_snippet_mut(&mut self, id: Uuid) -> Option<&mut Snippet> {
        self.snippets.get_mut(&id)
    }

    /// Lists all snippets, by name
    ///
    /// The snippets live in a hash map, whose iteration order changes from one
    /// run to the next, so every list below is ordered here once instead of each
    /// caller sorting (or forgetting to): the Manage Snippets list, the picker,
    /// the terminal menu and `rustconn-cli snippet list` all read this order.
    #[must_use]
    pub fn list_snippets(&self) -> Vec<&Snippet> {
        self.sorted(SnippetSort::Name)
    }
    /// Lists all snippets in the given order (issue #466).
    #[must_use]
    pub fn list_snippets_sorted(&self, sort: SnippetSort) -> Vec<&Snippet> {
        self.sorted(sort)
    }
    fn sorted(&self, sort: SnippetSort) -> Vec<&Snippet> {
        let mut all: Vec<&Snippet> = self.snippets.values().collect();
        sort.sort(&mut all);
        all
    }

    /// Returns the total number of snippets
    #[must_use]
    pub fn snippet_count(&self) -> usize {
        self.snippets.len()
    }

    // ========== Category/Tag Organization ==========

    /// Gets all snippets in a specific category
    #[must_use]
    pub fn get_by_category(&self, category: &str) -> Vec<&Snippet> {
        let category_lower = category.to_lowercase();
        self.list_snippets()
            .into_iter()
            .filter(|s| {
                s.category
                    .as_ref()
                    .is_some_and(|c| c.to_lowercase() == category_lower)
            })
            .collect()
    }

    /// Gets all snippets without a category
    #[must_use]
    pub fn get_uncategorized(&self) -> Vec<&Snippet> {
        self.list_snippets()
            .into_iter()
            .filter(|s| s.category.is_none())
            .collect()
    }

    /// Gets all unique categories across all snippets
    #[must_use]
    pub fn get_all_categories(&self) -> Vec<String> {
        let mut categories: Vec<String> = self
            .snippets
            .values()
            .filter_map(|s| s.category.clone())
            .collect();

        categories.sort_unstable();
        categories.dedup();
        categories
    }

    /// Filters snippets by tag
    ///
    /// Returns all snippets that have the specified tag.
    /// Case-insensitive matching.
    #[must_use]
    pub fn filter_by_tag(&self, tag: &str) -> Vec<&Snippet> {
        let tag_lower = tag.to_lowercase();
        self.list_snippets()
            .into_iter()
            .filter(|s| s.tags.iter().any(|t| t.to_lowercase() == tag_lower))
            .collect()
    }

    /// Filters snippets by multiple tags (AND logic)
    ///
    /// Returns snippets that have ALL specified tags.
    #[must_use]
    pub fn filter_by_tags(&self, tags: &[String]) -> Vec<&Snippet> {
        let tags_lower: Vec<String> = tags.iter().map(|t| t.to_lowercase()).collect();
        self.list_snippets()
            .into_iter()
            .filter(|s| {
                let snippet_tags_lower: Vec<String> =
                    s.tags.iter().map(|t| t.to_lowercase()).collect();
                tags_lower
                    .iter()
                    .all(|tag| snippet_tags_lower.contains(tag))
            })
            .collect()
    }

    /// Gets all unique tags across all snippets
    #[must_use]
    pub fn get_all_tags(&self) -> Vec<String> {
        let mut tags: Vec<String> = self
            .snippets
            .values()
            .flat_map(|s| s.tags.iter().cloned())
            .collect();

        tags.sort_unstable();
        tags.dedup();
        tags
    }

    // ========== Search Functionality ==========

    /// Searches snippets by query string
    ///
    /// Matches against name, command content, description, and category.
    /// Case-insensitive matching.
    ///
    /// # Arguments
    ///
    /// * `query` - The search query string
    ///
    /// # Returns
    ///
    /// A vector of references to matching snippets
    #[must_use]
    pub fn search(&self, query: &str) -> Vec<&Snippet> {
        let query_lower = query.to_lowercase();
        self.list_snippets()
            .into_iter()
            .filter(|snippet| {
                // Match name
                if snippet.name.to_lowercase().contains(&query_lower) {
                    return true;
                }

                // Match command content
                if snippet.command.to_lowercase().contains(&query_lower) {
                    return true;
                }

                // Match description
                if let Some(ref desc) = snippet.description
                    && desc.to_lowercase().contains(&query_lower)
                {
                    return true;
                }

                // Match category
                if let Some(ref cat) = snippet.category
                    && cat.to_lowercase().contains(&query_lower)
                {
                    return true;
                }

                // Match tags
                snippet
                    .tags
                    .iter()
                    .any(|tag| tag.to_lowercase().contains(&query_lower))
            })
            .collect()
    }

    // ========== Variable Extraction and Substitution ==========

    /// Extracts all unique variable names from a command template
    ///
    /// Variables are in the format `${var_name}` where `var_name` can contain
    /// alphanumeric characters and underscores.
    ///
    /// # Arguments
    ///
    /// * `command` - The command template to extract variables from
    ///
    /// # Returns
    ///
    /// A vector of unique variable names found in the template
    ///
    /// # Panics
    ///
    /// Panics if the internal regex pattern is invalid (should never happen).
    #[must_use]
    pub fn extract_variables(command: &str) -> Vec<String> {
        // Delegate to the single canonical extractor so snippet execution, the
        // GUI variable-prompt form and the CLI all agree on which names a
        // template yields and in what order (first-seen / template order). This
        // used to dedup via a HashSet and sort alphabetically; the sort was
        // never relied on (the property tests compare as sets), and template
        // order reads more naturally in the prompt form.
        crate::variables::extract_variable_names(command)
    }

    /// Creates `SnippetVariable` objects from extracted variable names
    ///
    /// # Arguments
    ///
    /// * `command` - The command template to extract variables from
    ///
    /// # Returns
    ///
    /// A vector of `SnippetVariable` objects for each unique variable
    #[must_use]
    pub fn extract_variable_objects(command: &str) -> Vec<SnippetVariable> {
        Self::extract_variables(command)
            .into_iter()
            .map(SnippetVariable::new)
            .collect()
    }

    /// Substitutes variables in a command template with provided values
    ///
    /// # Arguments
    ///
    /// * `command` - The command template with `${var_name}` placeholders
    /// * `values` - A map of variable names to their replacement values
    ///
    /// # Returns
    ///
    /// The command with all variables substituted. Variables without
    /// provided values are left unchanged.
    ///
    /// # Panics
    ///
    /// Panics if the internal regex pattern is invalid (should never happen).
    #[must_use]
    pub fn substitute_variables(command: &str, values: &HashMap<String, String>) -> String {
        VARIABLE_REGEX
            .replace_all(command, |caps: &regex::Captures| {
                let var_name = caps.get(1).map_or("", |m| m.as_str());
                values
                    .get(var_name)
                    .cloned()
                    .unwrap_or_else(|| caps[0].to_string())
            })
            .to_string()
    }

    /// Substitutes variables using the snippet's defined variables with defaults
    ///
    /// # Arguments
    ///
    /// * `snippet` - The snippet containing the command and variable definitions
    /// * `values` - A map of variable names to their replacement values
    ///
    /// # Returns
    ///
    /// The command with all variables substituted. Variables without
    /// provided values use their default values if defined.
    #[must_use]
    pub fn substitute_with_defaults(snippet: &Snippet, values: &HashMap<String, String>) -> String {
        // Build a combined values map with defaults
        let mut combined_values = HashMap::new();

        // First, add defaults from snippet variables
        for var in &snippet.variables {
            if let Some(ref default) = var.default_value {
                combined_values.insert(var.name.clone(), default.clone());
            }
        }

        // Then, override with provided values
        for (key, value) in values {
            combined_values.insert(key.clone(), value.clone());
        }

        Self::substitute_variables(&snippet.command, &combined_values)
    }

    /// Checks variable values for dangerous shell metacharacters
    ///
    /// Returns a list of variable names whose values contain potentially
    /// dangerous shell metacharacters (`;`, `|`, `&`, `` ` ``, `$()`, etc.)
    /// that could lead to command injection when executed via `sh -c`.
    ///
    /// This is a best-effort check — it does not guarantee safety.
    /// Use it as a warning mechanism before shell execution.
    #[must_use]
    pub fn check_shell_safety(values: &HashMap<String, String>) -> Vec<String> {
        /// Characters and patterns that are dangerous in shell context
        const SHELL_METACHARACTERS: &[char] = &[';', '|', '&', '`', '$', '>', '<'];

        values
            .iter()
            .filter(|(_, value)| {
                value.chars().any(|c| SHELL_METACHARACTERS.contains(&c))
                    || value.contains("$(")
                    || value.contains("${")
            })
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// Validates that all required variables have values
    ///
    /// # Arguments
    ///
    /// * `snippet` - The snippet to validate
    /// * `values` - The provided variable values
    ///
    /// # Returns
    ///
    /// A list of variable names that are missing values (no provided value and no default)
    #[must_use]
    pub fn get_missing_variables(
        snippet: &Snippet,
        values: &HashMap<String, String>,
    ) -> Vec<String> {
        let required_vars = Self::extract_variables(&snippet.command);

        required_vars
            .into_iter()
            .filter(|var_name| {
                // Check if value is provided
                if values.contains_key(var_name) {
                    return false;
                }

                // Check if default exists
                let has_default = snippet
                    .variables
                    .iter()
                    .any(|v| &v.name == var_name && v.default_value.is_some());

                !has_default
            })
            .collect()
    }

    // ========== Persistence ==========

    /// Persists all snippets to storage
    ///
    /// Merged with the file (see [`ConfigManager::save_snippets_merged`]), so a
    /// snippet another process wrote since this one loaded is kept and taken in.
    fn persist_snippets(&mut self) -> ConfigResult<()> {
        let mine: Vec<Snippet> = self.snippets.values().cloned().collect();
        let merged = self
            .config_manager
            .save_snippets_merged(&self.base, || Some(mine))?;
        if let Some(merged) = merged {
            self.snippets = merged.into_iter().map(|s| (s.id, s)).collect();
        }
        Ok(())
    }

    /// Reloads snippets from storage
    ///
    /// # Errors
    ///
    /// Returns an error if loading fails.
    pub fn reload(&mut self) -> ConfigResult<()> {
        let snippets_vec = self.config_manager.load_snippets()?;

        self.base = shared_base(snippets_vec.clone());
        self.snippets = snippets_vec.into_iter().map(|s| (s.id, s)).collect();

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn create_test_manager() -> (SnippetManager, TempDir) {
        let temp_dir = TempDir::new().unwrap();
        let config_manager = ConfigManager::with_config_dir(temp_dir.path().to_path_buf());
        let manager = SnippetManager::new_empty(config_manager);
        (manager, temp_dir)
    }

    #[test]
    fn test_create_snippet() {
        let (mut manager, _temp) = create_test_manager();

        let id = manager
            .create_snippet("List files".to_string(), "ls -la".to_string())
            .unwrap();

        assert_eq!(manager.snippet_count(), 1);
        let snippet = manager.get_snippet(id).unwrap();
        assert_eq!(snippet.name, "List files");
        assert_eq!(snippet.command, "ls -la");
    }

    #[test]
    fn test_update_snippet() {
        let (mut manager, _temp) = create_test_manager();

        let id = manager
            .create_snippet("List files".to_string(), "ls -la".to_string())
            .unwrap();

        let mut updated = manager.get_snippet(id).unwrap().clone();
        updated.name = "List all files".to_string();
        updated.command = "ls -la --color".to_string();

        manager.update_snippet(id, updated).unwrap();

        let snippet = manager.get_snippet(id).unwrap();
        assert_eq!(snippet.name, "List all files");
        assert_eq!(snippet.command, "ls -la --color");
    }

    #[test]
    fn a_synced_snippet_keeps_the_time_of_the_device_that_changed_it() {
        let (mut manager, _temp) = create_test_manager();
        let id = manager
            .create_snippet("List files".to_string(), "ls -la".to_string())
            .unwrap();
        let remote_time = chrono::Utc::now() - chrono::Duration::days(3);

        let mut synced = manager.get_snippet(id).unwrap().clone();
        synced.name = "From the other device".to_string();
        synced.updated_at = remote_time;
        manager.update_snippet_from_sync(id, synced).unwrap();
        let kept = manager.get_snippet(id).unwrap();
        assert_eq!(kept.name, "From the other device");
        assert_eq!(kept.updated_at, remote_time);

        // A local edit still stamps the current time.
        let mut local = kept.clone();
        local.updated_at = remote_time;
        manager.update_snippet(id, local).unwrap();
        assert!(manager.get_snippet(id).unwrap().updated_at > remote_time);
    }

    #[test]
    fn test_confirm_before_run_defaults_off_and_survives_a_round_trip() {
        let (mut manager, _temp) = create_test_manager();

        // A snippet created the plain way must keep running on one activation —
        // the flag is opt-in, so an upgrade cannot start prompting for existing
        // snippets.
        let plain = manager
            .create_snippet("List files".to_string(), "ls -la".to_string())
            .unwrap();
        assert!(!manager.get_snippet(plain).unwrap().confirm_before_run);

        let guarded = manager
            .create_snippet_from(
                Snippet::new("Wipe disk".to_string(), "mkfs.ext4 /dev/sdb".to_string())
                    .with_confirm_before_run(true),
            )
            .unwrap();
        assert!(manager.get_snippet(guarded).unwrap().confirm_before_run);

        // Persisted and read back, not just held in the in-memory map.
        manager.reload().unwrap();
        assert!(manager.get_snippet(guarded).unwrap().confirm_before_run);
        assert!(!manager.get_snippet(plain).unwrap().confirm_before_run);

        // And the flag is editable in both directions.
        let mut cleared = manager.get_snippet(guarded).unwrap().clone();
        cleared.confirm_before_run = false;
        manager.update_snippet(guarded, cleared).unwrap();
        manager.reload().unwrap();
        assert!(!manager.get_snippet(guarded).unwrap().confirm_before_run);
    }

    #[test]
    fn test_delete_snippet() {
        let (mut manager, _temp) = create_test_manager();

        let id = manager
            .create_snippet("List files".to_string(), "ls -la".to_string())
            .unwrap();

        assert_eq!(manager.snippet_count(), 1);
        manager.delete_snippet(id).unwrap();
        assert_eq!(manager.snippet_count(), 0);
        assert!(manager.get_snippet(id).is_none());
    }

    #[test]
    fn test_get_by_category() {
        let (mut manager, _temp) = create_test_manager();

        let snippet1 = Snippet::new("List files".to_string(), "ls -la".to_string())
            .with_category("filesystem");
        let snippet2 =
            Snippet::new("Disk usage".to_string(), "df -h".to_string()).with_category("filesystem");
        let snippet3 = Snippet::new("Network info".to_string(), "ip addr".to_string())
            .with_category("network");

        manager.create_snippet_from(snippet1).unwrap();
        manager.create_snippet_from(snippet2).unwrap();
        manager.create_snippet_from(snippet3).unwrap();

        let fs_snippets = manager.get_by_category("filesystem");
        assert_eq!(fs_snippets.len(), 2);

        let net_snippets = manager.get_by_category("network");
        assert_eq!(net_snippets.len(), 1);
    }

    #[test]
    fn test_filter_by_tag() {
        let (mut manager, _temp) = create_test_manager();

        let snippet1 = Snippet::new("List files".to_string(), "ls -la".to_string())
            .with_tags(vec!["common".to_string(), "filesystem".to_string()]);
        let snippet2 = Snippet::new("Disk usage".to_string(), "df -h".to_string())
            .with_tags(vec!["common".to_string()]);

        manager.create_snippet_from(snippet1).unwrap();
        manager.create_snippet_from(snippet2).unwrap();

        let common_snippets = manager.filter_by_tag("common");
        assert_eq!(common_snippets.len(), 2);

        let fs_snippets = manager.filter_by_tag("filesystem");
        assert_eq!(fs_snippets.len(), 1);
    }

    #[test]
    fn test_search_by_name() {
        let (mut manager, _temp) = create_test_manager();

        manager
            .create_snippet("List files".to_string(), "ls -la".to_string())
            .unwrap();
        manager
            .create_snippet("Disk usage".to_string(), "df -h".to_string())
            .unwrap();

        let results = manager.search("list");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].name, "List files");
    }

    #[test]
    fn test_search_by_command() {
        let (mut manager, _temp) = create_test_manager();

        manager
            .create_snippet("List files".to_string(), "ls -la".to_string())
            .unwrap();
        manager
            .create_snippet("Disk usage".to_string(), "df -h".to_string())
            .unwrap();

        let results = manager.search("df");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].name, "Disk usage");
    }

    #[test]
    fn test_extract_variables_simple() {
        let command = "ssh ${user}@${host}";
        let vars = SnippetManager::extract_variables(command);

        assert_eq!(vars.len(), 2);
        assert!(vars.contains(&"host".to_string()));
        assert!(vars.contains(&"user".to_string()));
    }

    #[test]
    fn test_extract_variables_with_underscores() {
        let command = "curl -u ${api_user}:${api_key} ${base_url}/endpoint";
        let vars = SnippetManager::extract_variables(command);

        assert_eq!(vars.len(), 3);
        assert!(vars.contains(&"api_user".to_string()));
        assert!(vars.contains(&"api_key".to_string()));
        assert!(vars.contains(&"base_url".to_string()));
    }

    #[test]
    fn test_extract_variables_duplicates() {
        let command = "echo ${var} && echo ${var}";
        let vars = SnippetManager::extract_variables(command);

        assert_eq!(vars.len(), 1);
        assert!(vars.contains(&"var".to_string()));
    }

    #[test]
    fn test_extract_variables_no_variables() {
        let command = "ls -la";
        let vars = SnippetManager::extract_variables(command);

        assert!(vars.is_empty());
    }

    #[test]
    fn test_extract_variables_invalid_format() {
        // These should NOT be extracted as variables
        let command = "$var ${} ${123} ${}";
        let vars = SnippetManager::extract_variables(command);

        assert!(vars.is_empty());
    }

    #[test]
    fn test_substitute_variables() {
        let command = "ssh ${user}@${host}";
        let mut values = HashMap::new();
        values.insert("user".to_string(), "admin".to_string());
        values.insert("host".to_string(), "example.com".to_string());

        let result = SnippetManager::substitute_variables(command, &values);
        assert_eq!(result, "ssh admin@example.com");
    }

    #[test]
    fn test_substitute_variables_partial() {
        let command = "ssh ${user}@${host}";
        let mut values = HashMap::new();
        values.insert("user".to_string(), "admin".to_string());
        // host is not provided

        let result = SnippetManager::substitute_variables(command, &values);
        assert_eq!(result, "ssh admin@${host}");
    }

    #[test]
    fn test_substitute_with_defaults() {
        let snippet = Snippet::new(
            "SSH".to_string(),
            "ssh ${user}@${host} -p ${port}".to_string(),
        )
        .with_variables(vec![
            SnippetVariable::new("user".to_string()),
            SnippetVariable::new("host".to_string()),
            SnippetVariable::new("port".to_string()).with_default("22"),
        ]);

        let mut values = HashMap::new();
        values.insert("user".to_string(), "admin".to_string());
        values.insert("host".to_string(), "example.com".to_string());
        // port uses default

        let result = SnippetManager::substitute_with_defaults(&snippet, &values);
        assert_eq!(result, "ssh admin@example.com -p 22");
    }

    #[test]
    fn test_get_missing_variables() {
        let snippet = Snippet::new(
            "SSH".to_string(),
            "ssh ${user}@${host} -p ${port}".to_string(),
        )
        .with_variables(vec![
            SnippetVariable::new("user".to_string()),
            SnippetVariable::new("host".to_string()),
            SnippetVariable::new("port".to_string()).with_default("22"),
        ]);

        let mut values = HashMap::new();
        values.insert("user".to_string(), "admin".to_string());
        // host and port are not provided, but port has a default

        let missing = SnippetManager::get_missing_variables(&snippet, &values);
        assert_eq!(missing.len(), 1);
        assert!(missing.contains(&"host".to_string()));
    }

    #[test]
    fn test_get_all_categories() {
        let (mut manager, _temp) = create_test_manager();

        let snippet1 = Snippet::new("s1".to_string(), "cmd1".to_string()).with_category("cat_a");
        let snippet2 = Snippet::new("s2".to_string(), "cmd2".to_string()).with_category("cat_b");
        let snippet3 = Snippet::new("s3".to_string(), "cmd3".to_string()).with_category("cat_a");

        manager.create_snippet_from(snippet1).unwrap();
        manager.create_snippet_from(snippet2).unwrap();
        manager.create_snippet_from(snippet3).unwrap();

        let categories = manager.get_all_categories();
        assert_eq!(categories.len(), 2);
        assert!(categories.contains(&"cat_a".to_string()));
        assert!(categories.contains(&"cat_b".to_string()));
    }

    #[test]
    fn test_get_all_tags() {
        let (mut manager, _temp) = create_test_manager();

        let snippet1 =
            Snippet::new("s1".to_string(), "cmd1".to_string()).with_tags(vec!["tag1".to_string()]);
        let snippet2 = Snippet::new("s2".to_string(), "cmd2".to_string())
            .with_tags(vec!["tag1".to_string(), "tag2".to_string()]);

        manager.create_snippet_from(snippet1).unwrap();
        manager.create_snippet_from(snippet2).unwrap();

        let tags = manager.get_all_tags();
        assert_eq!(tags.len(), 2);
        assert!(tags.contains(&"tag1".to_string()));
        assert!(tags.contains(&"tag2".to_string()));
    }

    /// A snippet with fixed dates, so the order under test does not depend on the clock.
    fn dated(name: &str, created_secs: i64, updated_secs: i64) -> Snippet {
        let mut snippet = Snippet::new(name.to_string(), "true".to_string());
        snippet.created_at = chrono::DateTime::from_timestamp(created_secs, 0).unwrap();
        snippet.updated_at = chrono::DateTime::from_timestamp(updated_secs, 0).unwrap();
        snippet
    }

    fn names(snippets: &[&Snippet]) -> Vec<String> {
        snippets.iter().map(|s| s.name.clone()).collect()
    }

    /// Issue #466: the list came out of a hash map, so its order changed from one
    /// run to the next. The default is now name, A to Z, ignoring case.
    #[test]
    fn test_list_snippets_is_ordered_by_name_ignoring_case() {
        let (mut manager, _temp) = create_test_manager();
        for name in ["pwd", "Disk usage", "alpha", "Zeta", "beta"] {
            manager.create_snippet_from(dated(name, 1, 1)).unwrap();
        }

        assert_eq!(
            names(&manager.list_snippets()),
            ["alpha", "beta", "Disk usage", "pwd", "Zeta"]
        );
    }

    #[test]
    fn test_sort_by_created_is_newest_first() {
        let (mut manager, _temp) = create_test_manager();
        manager.create_snippet_from(dated("old", 100, 900)).unwrap();
        manager.create_snippet_from(dated("new", 300, 200)).unwrap();
        manager.create_snippet_from(dated("mid", 200, 500)).unwrap();

        assert_eq!(
            names(&manager.list_snippets_sorted(SnippetSort::Created)),
            ["new", "mid", "old"]
        );
    }

    #[test]
    fn test_sort_by_modified_is_most_recent_first() {
        let (mut manager, _temp) = create_test_manager();
        manager.create_snippet_from(dated("old", 100, 900)).unwrap();
        manager.create_snippet_from(dated("new", 300, 200)).unwrap();
        manager.create_snippet_from(dated("mid", 200, 500)).unwrap();

        assert_eq!(
            names(&manager.list_snippets_sorted(SnippetSort::Modified)),
            ["old", "mid", "new"]
        );
    }

    /// An import creates many snippets in one instant; equal dates must still
    /// come out in a readable, repeatable order.
    #[test]
    fn test_equal_dates_fall_back_to_name() {
        let (mut manager, _temp) = create_test_manager();
        for name in ["c", "a", "b"] {
            manager.create_snippet_from(dated(name, 50, 50)).unwrap();
        }

        for sort in [SnippetSort::Created, SnippetSort::Modified] {
            assert_eq!(names(&manager.list_snippets_sorted(sort)), ["a", "b", "c"]);
        }
    }

    /// The filters hand back the same stable order, not the map's.
    #[test]
    fn test_search_and_category_results_are_ordered() {
        let (mut manager, _temp) = create_test_manager();
        for name in ["net-c", "net-a", "net-b"] {
            let mut snippet = dated(name, 1, 1);
            snippet.category = Some("net".to_string());
            manager.create_snippet_from(snippet).unwrap();
        }

        assert_eq!(names(&manager.search("net")), ["net-a", "net-b", "net-c"]);
        assert_eq!(
            names(&manager.get_by_category("net")),
            ["net-a", "net-b", "net-c"]
        );
    }

    #[test]
    fn test_snippet_sort_index_round_trips() {
        for sort in SnippetSort::all() {
            assert_eq!(SnippetSort::from_index(sort.index()), *sort);
        }
        // A dropdown with no selection reports GTK_INVALID_LIST_POSITION (u32::MAX).
        assert_eq!(SnippetSort::from_index(u32::MAX), SnippetSort::Name);
    }

    // ---- Two writers on one directory (the GUI and `rustconn-cli`) ----

    /// Two managers over one directory: the GUI's and the CLI's.
    fn two_writers(dir: &TempDir) -> (SnippetManager, SnippetManager) {
        let open = || {
            SnippetManager::new(ConfigManager::with_config_dir(dir.path().to_path_buf())).unwrap()
        };
        (open(), open())
    }

    fn on_disk(dir: &TempDir) -> Vec<String> {
        let mut names: Vec<String> = ConfigManager::with_config_dir(dir.path().to_path_buf())
            .load_snippets()
            .unwrap()
            .into_iter()
            .map(|s| s.name)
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
        cli.create_snippet("from-cli".into(), "echo cli".into())
            .unwrap();
        // The GUI loaded before the CLI wrote and now adds its own.
        gui.create_snippet("from-gui".into(), "echo gui".into())
            .unwrap();
        assert_eq!(on_disk(&dir), ["from-cli", "from-gui"]);
        // The GUI adopted the CLI's entry too.
        assert_eq!(gui.snippet_count(), 2);
        if encrypt {
            let raw = std::fs::read_to_string(dir.path().join("snippets.toml")).unwrap();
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
    fn edit_and_edit_of_one_snippet_keeps_the_newer() {
        let dir = TempDir::new().unwrap();
        let (mut seed, _) = two_writers(&dir);
        let id = seed.create_snippet("s".into(), "echo".into()).unwrap();
        let (mut gui, mut cli) = two_writers(&dir);

        let mut edit = cli.get_snippet(id).unwrap().clone();
        edit.command = "echo cli".into();
        cli.update_snippet(id, edit).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let mut edit = gui.get_snippet(id).unwrap().clone();
        edit.command = "echo gui".into();
        gui.update_snippet(id, edit).unwrap();

        let loaded = ConfigManager::with_config_dir(dir.path().to_path_buf())
            .load_snippets()
            .unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].command, "echo gui");
    }

    #[test]
    fn an_edit_on_the_other_side_is_not_undone_by_a_stale_save() {
        let dir = TempDir::new().unwrap();
        let (mut seed, _) = two_writers(&dir);
        let id = seed.create_snippet("s".into(), "echo".into()).unwrap();
        let (mut gui, mut cli) = two_writers(&dir);

        let mut edit = cli.get_snippet(id).unwrap().clone();
        edit.command = "echo cli".into();
        cli.update_snippet(id, edit).unwrap();
        // The GUI only adds another snippet; its copy of `s` is stale.
        gui.create_snippet("other".into(), "x".into()).unwrap();

        assert_eq!(gui.get_snippet(id).unwrap().command, "echo cli");
        let loaded = ConfigManager::with_config_dir(dir.path().to_path_buf())
            .load_snippets()
            .unwrap();
        assert_eq!(loaded.len(), 2);
        assert!(loaded.iter().any(|s| s.command == "echo cli"));
    }

    #[test]
    fn delete_here_beats_an_edit_there_and_edit_here_beats_a_delete_there() {
        let dir = TempDir::new().unwrap();
        let (mut seed, _) = two_writers(&dir);
        let id = seed.create_snippet("s".into(), "echo".into()).unwrap();

        // GUI deletes, CLI edited first: the user's delete stands.
        let (mut gui, mut cli) = two_writers(&dir);
        let mut edit = cli.get_snippet(id).unwrap().clone();
        edit.command = "edited".into();
        cli.update_snippet(id, edit).unwrap();
        gui.delete_snippet(id).unwrap();
        assert!(on_disk(&dir).is_empty());
        assert_eq!(gui.snippet_count(), 0);

        // CLI edits what the GUI already deleted: the edit is kept.
        let (mut seed, _) = two_writers(&dir);
        let id = seed.create_snippet("t".into(), "echo".into()).unwrap();
        let (mut gui, mut cli) = two_writers(&dir);
        gui.delete_snippet(id).unwrap();
        let mut edit = cli.get_snippet(id).unwrap().clone();
        edit.command = "edited".into();
        cli.update_snippet(id, edit).unwrap();
        assert_eq!(on_disk(&dir), ["t"]);
    }

    #[test]
    fn a_deleted_snippet_adopted_from_the_other_side_can_be_deleted() {
        let dir = TempDir::new().unwrap();
        let (mut gui, mut cli) = two_writers(&dir);
        let id = cli.create_snippet("c".into(), "x".into()).unwrap();
        gui.create_snippet("g".into(), "x".into()).unwrap();
        assert!(gui.get_snippet(id).is_some());
        gui.delete_snippet(id).unwrap();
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
                        SnippetManager::new(ConfigManager::with_config_dir(path)).unwrap();
                    for n in 0..5 {
                        manager
                            .create_snippet(format!("w{writer}-{n}"), "x".into())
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

    #[test]
    fn an_old_file_without_timestamps_still_loads() {
        let dir = TempDir::new().unwrap();
        std::fs::write(
            dir.path().join("snippets.toml"),
            "[[snippets]]\nid = \"6f1f0b3e-9d0a-4c52-8f43-0b7a6a3e2c11\"\nname = \"old\"\ncommand = \"ls\"\n",
        )
        .unwrap();
        assert_eq!(on_disk(&dir), ["old"]);
    }
}
