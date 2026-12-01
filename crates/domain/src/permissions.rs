//! Permissions and roles. A permission is a text key (`library.manage`, `plugin.trakt.use`), a role is a
//! named set of permission patterns managed by the administrator. A pattern may contain `*`
//! as one segment (`plugin.*.use`), a trailing `*` covers the rest (`plugin.trakt.*`) and a lone
//! `*` means everything (only the built-in administrator role).

use serde::Serialize;
use utoipa::ToSchema;

/// Built-in administrator role (everything, cannot be changed or deleted).
pub const ADMIN_ROLE: &str = "admin";
/// Built-in default role (permissions can be edited, but it cannot be deleted).
pub const USER_ROLE: &str = "user";
/// All permissions.
pub const ALL: &str = "*";

/// Core permissions.
pub mod keys {
    // watching (regular users)
    /// Downloading the original file.
    pub const PLAYBACK_DOWNLOAD: &str = "playback.download";
    /// Audio conversion during playback (loads the server); remux is always allowed.
    pub const PLAYBACK_TRANSCODE: &str = "playback.transcode";
    /// Creating custom lists.
    pub const LISTS_CREATE: &str = "lists.create";
    /// Sharing custom lists with others.
    pub const LISTS_SHARE: &str = "lists.share";
    /// Pairing TVs and other devices to the user own account.
    pub const DEVICES_PAIR: &str = "devices.pair";
    /// Changing the user own password.
    pub const PROFILE_PASSWORD: &str = "profile.password";
    // library
    /// Adding titles and files.
    pub const LIBRARY_ADD: &str = "library.add";
    /// Editing metadata, images, TMDB matching and files.
    pub const LIBRARY_EDIT: &str = "library.edit";
    /// Deleting titles and files (files on disk remain).
    pub const LIBRARY_DELETE: &str = "library.delete";
    /// Scanning folders and the findings queue.
    /// Deleting version files from disk too (in addition to `library.delete`).
    pub const LIBRARY_DELETE_FILES: &str = "library.delete_files";
    pub const LIBRARY_PENDING: &str = "library.pending";
    /// Notifications about new files in Found (the bell).
    pub const LIBRARY_NOTIFY_PENDING: &str = "library.notify_pending";
    /// Searching and downloading subtitles from providers.
    pub const SUBTITLES_DOWNLOAD: &str = "subtitles.download";
    /// Uploading, attaching and deleting subtitles and external tracks.
    pub const SUBTITLES_UPLOAD: &str = "subtitles.upload";
    /// Generating a compatible audio track (loads the server).
    pub const AUDIO_GENERATE: &str = "audio.generate";
    /// Storage roots, disk browsing, source transforms.
    pub const STORAGE_MANAGE: &str = "storage.manage";
    // server administration
    /// Running jobs and the job queue.
    pub const TASKS_RUN: &str = "tasks.run";
    /// Job scheduling.
    pub const TASKS_SCHEDULE: &str = "tasks.schedule";
    /// Installing, updating and removing plugins.
    pub const PLUGINS_INSTALL: &str = "plugins.install";
    /// Enabling, disabling, restarting and configuring plugins.
    pub const PLUGINS_CONFIGURE: &str = "plugins.configure";
    /// Server settings and secret keys.
    pub const SETTINGS_MANAGE: &str = "settings.manage";
    /// Users (creation, roles, passwords, blocking).
    pub const USERS_MANAGE: &str = "users.manage";
    /// Managing roles and their permissions.
    pub const ROLES_MANAGE: &str = "roles.manage";
    /// Devices of all users.
    pub const DEVICES_MANAGE: &str = "devices.manage";
    /// Server overview (library, who is playing what, activity, recently added).
    pub const SYSTEM_OVERVIEW: &str = "system.overview";
    /// System information and all live events.
    pub const SYSTEM_INFO: &str = "system.info";
    /// Server logs.
    pub const SYSTEM_LOGS: &str = "system.logs";
}

/// Permission group in administration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PermissionGroup {
    Playback,
    Library,
    Administration,
    Plugins,
}

/// Core permissions with a group (labels are translated by the client by key).
pub const CORE: &[(&str, PermissionGroup)] = &[
    (keys::PLAYBACK_DOWNLOAD, PermissionGroup::Playback),
    (keys::PLAYBACK_TRANSCODE, PermissionGroup::Playback),
    (keys::LISTS_CREATE, PermissionGroup::Playback),
    (keys::LISTS_SHARE, PermissionGroup::Playback),
    (keys::DEVICES_PAIR, PermissionGroup::Playback),
    (keys::PROFILE_PASSWORD, PermissionGroup::Playback),
    (keys::LIBRARY_ADD, PermissionGroup::Library),
    (keys::LIBRARY_EDIT, PermissionGroup::Library),
    (keys::LIBRARY_DELETE, PermissionGroup::Library),
    (keys::LIBRARY_DELETE_FILES, PermissionGroup::Library),
    (keys::LIBRARY_PENDING, PermissionGroup::Library),
    (keys::LIBRARY_NOTIFY_PENDING, PermissionGroup::Library),
    (keys::SUBTITLES_DOWNLOAD, PermissionGroup::Library),
    (keys::SUBTITLES_UPLOAD, PermissionGroup::Library),
    (keys::AUDIO_GENERATE, PermissionGroup::Library),
    (keys::STORAGE_MANAGE, PermissionGroup::Library),
    (keys::TASKS_RUN, PermissionGroup::Administration),
    (keys::TASKS_SCHEDULE, PermissionGroup::Administration),
    (keys::PLUGINS_INSTALL, PermissionGroup::Administration),
    (keys::PLUGINS_CONFIGURE, PermissionGroup::Administration),
    (keys::SETTINGS_MANAGE, PermissionGroup::Administration),
    (keys::USERS_MANAGE, PermissionGroup::Administration),
    (keys::ROLES_MANAGE, PermissionGroup::Administration),
    (keys::DEVICES_MANAGE, PermissionGroup::Administration),
    (keys::SYSTEM_OVERVIEW, PermissionGroup::Administration),
    (keys::SYSTEM_INFO, PermissionGroup::Administration),
    (keys::SYSTEM_LOGS, PermissionGroup::Administration),
];

/// Permissions with which a user manages library content (sees file and track details).
pub const LIBRARY_STAFF: &[&str] = &[
    keys::LIBRARY_ADD,
    keys::LIBRARY_EDIT,
    keys::LIBRARY_DELETE,
    keys::SUBTITLES_DOWNLOAD,
    keys::SUBTITLES_UPLOAD,
    keys::AUDIO_GENERATE,
];

/// Permissions of the default `user` role after installation.
pub const USER_DEFAULTS: &[&str] = &[
    keys::PLAYBACK_DOWNLOAD,
    keys::PLAYBACK_TRANSCODE,
    keys::LISTS_CREATE,
    keys::LISTS_SHARE,
    keys::DEVICES_PAIR,
    keys::PROFILE_PASSWORD,
    "plugin.*.use",
];

/// Permission to use a plugin (its settings in My plugins, actions, rows).
pub fn plugin_use(plugin_id: &str) -> String {
    format!("plugin.{plugin_id}.use")
}

/// Custom plugin permission (`plugin.<id>.<key>`).
pub fn plugin_permission(plugin_id: &str, key: &str) -> String {
    format!("plugin.{plugin_id}.{key}")
}

/// Does a permission pattern cover the key? Segment `*` = one arbitrary segment, trailing `*` = the rest.
pub fn matches(pattern: &str, key: &str) -> bool {
    if pattern == ALL {
        return true;
    }
    let pattern: Vec<&str> = pattern.split('.').collect();
    let key: Vec<&str> = key.split('.').collect();
    for (i, p) in pattern.iter().enumerate() {
        let last = i == pattern.len() - 1;
        match (*p, key.get(i)) {
            ("*", Some(_)) if last => return true,
            ("*", Some(_)) => {}
            (p, Some(k)) if p == *k => {}
            _ => return false,
        }
    }
    pattern.len() == key.len()
}

/// Role permissions (patterns).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PermissionSet {
    patterns: Vec<String>,
}

impl PermissionSet {
    pub fn new(patterns: Vec<String>) -> Self {
        Self { patterns }
    }

    /// All permissions (administrator).
    pub fn all() -> Self {
        Self::new(vec![ALL.to_owned()])
    }

    pub fn allows(&self, key: &str) -> bool {
        self.patterns.iter().any(|p| matches(p, key))
    }

    pub fn is_all(&self) -> bool {
        self.patterns.iter().any(|p| p == ALL)
    }

    pub fn patterns(&self) -> &[String] {
        &self.patterns
    }
}

/// Is the pattern valid for a custom role? `known` = existing permissions (core and plugins).
/// Plugin patterns with a wildcard are allowed even for plugins that are not installed yet.
pub fn validate_pattern(pattern: &str, known: impl Fn(&str) -> bool) -> Result<(), String> {
    if pattern == ALL {
        return Err("only the built-in administrator role has all permissions".into());
    }
    if known(pattern) {
        return Ok(());
    }
    let segments: Vec<&str> = pattern.split('.').collect();
    let valid_segment = |s: &str| {
        s == "*"
            || (!s.is_empty()
                && s.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'
                }))
    };
    if segments.len() >= 2
        && segments[0] == "plugin"
        && pattern.contains('*')
        && segments[1..].iter().all(|s| valid_segment(s))
    {
        return Ok(());
    }
    Err(format!("unknown permission {pattern}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards() {
        assert!(matches("*", "library.manage"));
        assert!(matches("library.manage", "library.manage"));
        assert!(!matches("library.manage", "library.manage.extra"));
        assert!(!matches("library", "library.manage"));
        assert!(matches("plugin.*.use", "plugin.trakt.use"));
        assert!(!matches("plugin.*.use", "plugin.trakt.sync"));
        assert!(matches("plugin.trakt.*", "plugin.trakt.use"));
        assert!(matches("plugin.trakt.*", "plugin.trakt.lists.share"));
        assert!(!matches("plugin.trakt.*", "plugin.histra.use"));
        assert!(!matches("plugin.*.use", "plugin.use"));
    }

    #[test]
    fn sets() {
        let user = PermissionSet::new(USER_DEFAULTS.iter().map(|s| (*s).to_owned()).collect());
        assert!(user.allows(keys::PLAYBACK_DOWNLOAD));
        assert!(user.allows("plugin.histra.use"));
        assert!(!user.allows(keys::SETTINGS_MANAGE));
        assert!(!user.is_all());
        assert!(PermissionSet::all().allows(keys::USERS_MANAGE));
        assert!(
            PermissionSet::default()
                .allows(keys::LISTS_SHARE)
                .eq(&false)
        );
    }

    #[test]
    fn validation() {
        let known = |k: &str| CORE.iter().any(|(c, _)| *c == k) || k == "plugin.trakt.use";
        assert!(validate_pattern(keys::LIBRARY_ADD, known).is_ok());
        assert!(validate_pattern("plugin.trakt.use", known).is_ok());
        assert!(validate_pattern("plugin.*.use", known).is_ok());
        assert!(validate_pattern("plugin.newone.*", known).is_ok());
        assert!(validate_pattern("*", known).is_err());
        assert!(validate_pattern("library.*", known).is_err());
        assert!(validate_pattern("plugin.newone.use", known).is_err());
        assert!(validate_pattern("plugin.Bad.*", known).is_err());
    }
}
