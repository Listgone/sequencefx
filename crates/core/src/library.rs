use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::ipc::MaterializedEffect;
use crate::model::{
    AnimateTask, AssetCategory, BackgroundAsset, BackgroundPatch, CharacterTemplate,
    CharacterVariant, CompositionKeyframe, CompositionMatrix, Effect, EffectPatch, ExpressionItem,
    ExpressionPack, FlaAction, FlaProject, FrameInfo, ImportRequest,
};
use crate::{CoreError, Result, grouping::inspect_group};

const SCHEMA_VERSION: i64 = 6;
/// Bump when one-time schema/classification repairs in `Library::open` change so existing
/// libraries run them once again instead of on every bridge request.
const REPAIR_REVISION: &str = "3";
static STAGING_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub struct Library {
    root: PathBuf,
}

/// One consistent read of every list the desktop UI shows, loaded with a single connection.
#[derive(Clone, Debug, Default)]
pub struct LibrarySnapshot {
    pub effects: Vec<Effect>,
    pub trash: Vec<Effect>,
    pub fla_projects: Vec<FlaProject>,
    pub trashed_fla_projects: Vec<FlaProject>,
    pub backgrounds: Vec<BackgroundAsset>,
    pub trashed_backgrounds: Vec<BackgroundAsset>,
    pub expression_packs: Vec<ExpressionPack>,
    pub trashed_expression_packs: Vec<ExpressionPack>,
    pub character_templates: Vec<CharacterTemplate>,
    pub character_variants: Vec<CharacterVariant>,
    pub trashed_character_variants: Vec<CharacterVariant>,
}

/// Disk usage of the managed library components, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StorageUsage {
    pub blob_bytes: u64,
    pub variant_bytes: u64,
    pub cache_bytes: u64,
    pub database_bytes: u64,
}

impl StorageUsage {
    pub fn total_bytes(self) -> u64 {
        self.blob_bytes + self.variant_bytes + self.cache_bytes + self.database_bytes
    }
}

impl Library {
    /// Opens an existing library or initializes a new self-contained one at `root`.
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = absolute(root.as_ref())?;
        fs::create_dir_all(root.join(".sfx").join("blobs"))?;
        fs::create_dir_all(root.join(".sfx").join("cache"))?;
        fs::create_dir_all(root.join(".sfx").join("trash"))?;
        fs::create_dir_all(root.join(".sfx").join("staging"))?;
        let library = Self { root };
        let conn = library.connect()?;
        // Hot path: the Animate bridge opens the library for every short poll. Once the
        // schema is current, skip DDL and one-time repairs; only the cheap classification
        // sweep (which users may also trigger by editing the database) runs each time.
        let existing = {
            let has_meta: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='meta')",
                [],
                |row| row.get(0),
            )?;
            if has_meta {
                conn.query_row(
                    "SELECT value FROM meta WHERE key = 'schema_version'",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
            } else {
                None
            }
        };
        if existing.as_deref() == Some("6") {
            let revision = conn
                .query_row(
                    "SELECT value FROM meta WHERE key = 'repair_revision'",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            if revision.as_deref() != Some(REPAIR_REVISION) {
                ensure_character_sync_columns(&conn)?;
                repair_variant_subtypes(&conn)?;
                set_meta(&conn, "repair_revision", REPAIR_REVISION)?;
            }
            repair_expression_classifications(&conn)?;
            return Ok(library);
        }
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;
            CREATE TABLE IF NOT EXISTS meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS blobs (
                hash TEXT PRIMARY KEY,
                byte_size INTEGER NOT NULL,
                created_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS effects (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                fps REAL NOT NULL,
                width INTEGER NOT NULL,
                height INTEGER NOT NULL,
                frame_count INTEGER NOT NULL,
                format TEXT NOT NULL,
                content_hash TEXT NOT NULL,
                tags TEXT NOT NULL DEFAULT '[]',
                notes TEXT NOT NULL DEFAULT '',
                favorite INTEGER NOT NULL DEFAULT 0,
                category TEXT NOT NULL DEFAULT 'effect',
                subtype TEXT,
                group_name TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                deleted_at INTEGER
            );
            CREATE TABLE IF NOT EXISTS effect_frames (
                effect_id INTEGER NOT NULL REFERENCES effects(id) ON DELETE CASCADE,
                position INTEGER NOT NULL,
                blob_hash TEXT NOT NULL REFERENCES blobs(hash),
                original_name TEXT NOT NULL,
                extension TEXT NOT NULL,
                width INTEGER NOT NULL,
                height INTEGER NOT NULL,
                byte_size INTEGER NOT NULL,
                PRIMARY KEY (effect_id, position)
            );
            CREATE INDEX IF NOT EXISTS idx_effects_deleted ON effects(deleted_at);
            CREATE TABLE IF NOT EXISTS fla_projects (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                path TEXT NOT NULL UNIQUE,
                name TEXT NOT NULL,
                character_name TEXT NOT NULL,
                file_size INTEGER NOT NULL,
                modified_at INTEGER NOT NULL,
                indexed_at INTEGER NOT NULL,
                deleted_at INTEGER
            );
            CREATE TABLE IF NOT EXISTS fla_actions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id INTEGER NOT NULL REFERENCES fla_projects(id) ON DELETE CASCADE,
                symbol_name TEXT NOT NULL,
                action_name TEXT NOT NULL,
                subtype TEXT NOT NULL,
                frame_count INTEGER NOT NULL,
                ordinal INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS background_assets (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                path TEXT NOT NULL UNIQUE,
                name TEXT NOT NULL,
                subtype TEXT NOT NULL DEFAULT 'scene',
                group_name TEXT NOT NULL DEFAULT '',
                favorite INTEGER NOT NULL DEFAULT 0,
                notes TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                deleted_at INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_fla_projects_deleted ON fla_projects(deleted_at);
            CREATE INDEX IF NOT EXISTS idx_background_assets_deleted ON background_assets(deleted_at);
            CREATE TABLE IF NOT EXISTS expression_packs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                path TEXT NOT NULL UNIQUE,
                name TEXT NOT NULL,
                file_size INTEGER NOT NULL,
                modified_at INTEGER NOT NULL,
                indexed_at INTEGER NOT NULL,
                deleted_at INTEGER
            );
            CREATE TABLE IF NOT EXISTS expression_items (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                pack_id INTEGER NOT NULL REFERENCES expression_packs(id) ON DELETE CASCADE,
                symbol_name TEXT NOT NULL,
                display_name TEXT NOT NULL,
                subtype TEXT NOT NULL,
                frame_count INTEGER NOT NULL,
                suggested INTEGER NOT NULL DEFAULT 1,
                preview_status TEXT NOT NULL DEFAULT 'missing',
                preview_frame_count INTEGER NOT NULL DEFAULT 0,
                preview_width INTEGER NOT NULL DEFAULT 0,
                preview_height INTEGER NOT NULL DEFAULT 0,
                preview_fps REAL NOT NULL DEFAULT 24,
                preview_error TEXT NOT NULL DEFAULT '',
                preview_center_x REAL NOT NULL DEFAULT 0,
                preview_center_y REAL NOT NULL DEFAULT 0,
                ordinal INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS character_templates (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id INTEGER NOT NULL REFERENCES fla_projects(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                source_path TEXT NOT NULL,
                action_symbol TEXT NOT NULL,
                placeholder_symbol TEXT NOT NULL,
                frame_count INTEGER NOT NULL,
                keyframes_json TEXT NOT NULL,
                placeholder_width REAL NOT NULL DEFAULT 0,
                placeholder_height REAL NOT NULL DEFAULT 0,
                placeholder_center_x REAL NOT NULL DEFAULT 0,
                placeholder_center_y REAL NOT NULL DEFAULT 0,
                auto_orient_expressions INTEGER NOT NULL DEFAULT 1,
                mirror_expression INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS character_variants (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                template_id INTEGER NOT NULL,
                expression_item_id INTEGER REFERENCES expression_items(id) ON DELETE SET NULL,
                name TEXT NOT NULL,
                character_name TEXT NOT NULL,
                action_name TEXT NOT NULL,
                expression_name TEXT NOT NULL,
                expression_symbol TEXT NOT NULL,
                symbol_name TEXT NOT NULL,
                output_path TEXT NOT NULL,
                frame_count INTEGER NOT NULL,
                subtype TEXT NOT NULL,
                preview_status TEXT NOT NULL DEFAULT 'missing',
                preview_frame_count INTEGER NOT NULL DEFAULT 0,
                preview_width INTEGER NOT NULL DEFAULT 0,
                preview_height INTEGER NOT NULL DEFAULT 0,
                preview_fps REAL NOT NULL DEFAULT 24,
                preview_error TEXT NOT NULL DEFAULT '',
                mirror_expression INTEGER NOT NULL DEFAULT 0,
                output_modified_at INTEGER NOT NULL DEFAULT 0,
                output_size INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                deleted_at INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_character_variants_deleted
                ON character_variants(deleted_at);
            CREATE TABLE IF NOT EXISTS animate_tasks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                kind TEXT NOT NULL,
                target_id INTEGER NOT NULL,
                source_path TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'queued',
                error TEXT NOT NULL DEFAULT '',
                payload TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                UNIQUE(kind, target_id)
            );
            ",
        )?;
        let existing = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        match existing.as_deref() {
            Some("6") => {}
            Some("1") => {
                conn.execute_batch(
                    "
                    ALTER TABLE effects ADD COLUMN category TEXT NOT NULL DEFAULT 'effect';
                    ALTER TABLE effects ADD COLUMN subtype TEXT;
                    ALTER TABLE effects ADD COLUMN group_name TEXT NOT NULL DEFAULT '';
                    UPDATE meta SET value = '6' WHERE key = 'schema_version';
                    ",
                )?;
            }
            Some("2") => {
                conn.execute(
                    "UPDATE meta SET value = '6' WHERE key = 'schema_version'",
                    [],
                )?;
            }
            Some("3") => {
                conn.execute(
                    "UPDATE meta SET value = '6' WHERE key = 'schema_version'",
                    [],
                )?;
            }
            Some("4") => {
                conn.execute_batch(
                    "
                    ALTER TABLE expression_items ADD COLUMN preview_status TEXT NOT NULL DEFAULT 'missing';
                    ALTER TABLE expression_items ADD COLUMN preview_frame_count INTEGER NOT NULL DEFAULT 0;
                    ALTER TABLE expression_items ADD COLUMN preview_width INTEGER NOT NULL DEFAULT 0;
                    ALTER TABLE expression_items ADD COLUMN preview_height INTEGER NOT NULL DEFAULT 0;
                    ALTER TABLE expression_items ADD COLUMN preview_fps REAL NOT NULL DEFAULT 24;
                    ALTER TABLE expression_items ADD COLUMN preview_error TEXT NOT NULL DEFAULT '';
                    ALTER TABLE expression_items ADD COLUMN preview_center_x REAL NOT NULL DEFAULT 0;
                    ALTER TABLE expression_items ADD COLUMN preview_center_y REAL NOT NULL DEFAULT 0;
                    UPDATE meta SET value = '6' WHERE key = 'schema_version';
                    ",
                )?;
            }
            Some("5") => {}
            Some(version) => return Err(CoreError::Schema(version.to_string())),
            None => {
                conn.execute(
                    "INSERT INTO meta(key, value) VALUES('schema_version', ?1)",
                    [SCHEMA_VERSION.to_string()],
                )?;
            }
        }
        ensure_character_sync_columns(&conn)?;
        conn.execute("UPDATE meta SET value='6' WHERE key='schema_version'", [])?;
        repair_expression_classifications(&conn)?;
        repair_variant_subtypes(&conn)?;
        set_meta(&conn, "repair_revision", REPAIR_REVISION)?;
        Ok(library)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn sfx_dir(&self) -> PathBuf {
        self.root.join(".sfx")
    }

    pub fn blob_path(&self, hash: &str) -> Result<PathBuf> {
        validate_hash(hash)?;
        Ok(self.sfx_dir().join("blobs").join(&hash[..2]).join(hash))
    }

    fn cache_dir(&self, id: i64, content_hash: &str) -> Result<PathBuf> {
        if id <= 0 || content_hash.len() < 8 {
            return Err(CoreError::UnsafePath(PathBuf::from(format!(
                "{id}-{content_hash}"
            ))));
        }
        Ok(self
            .sfx_dir()
            .join("cache")
            .join("animate")
            .join(format!("{id}-{}", &content_hash[..12])))
    }

    fn connect(&self) -> Result<Connection> {
        let conn = Connection::open(self.sfx_dir().join("library.sqlite3"))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(3))?;
        Ok(conn)
    }

    pub fn list_active(&self) -> Result<Vec<Effect>> {
        self.list(false)
    }

    pub fn list_trash(&self) -> Result<Vec<Effect>> {
        self.list(true)
    }

    fn list(&self, deleted: bool) -> Result<Vec<Effect>> {
        let conn = self.connect()?;
        load_effects(&conn, deleted)
    }

    /// Loads every catalog list from a single SQLite connection for UI refreshes.
    pub fn snapshot(&self) -> Result<LibrarySnapshot> {
        let conn = self.connect()?;
        Ok(LibrarySnapshot {
            effects: load_effects(&conn, false)?,
            trash: load_effects(&conn, true)?,
            fla_projects: load_fla_projects(&conn, false)?,
            trashed_fla_projects: load_fla_projects(&conn, true)?,
            backgrounds: load_backgrounds(&conn, false)?,
            trashed_backgrounds: load_backgrounds(&conn, true)?,
            expression_packs: load_expression_packs(&conn, false)?,
            trashed_expression_packs: load_expression_packs(&conn, true)?,
            character_templates: load_character_templates(&conn)?,
            character_variants: load_character_variants(&conn, false)?,
            trashed_character_variants: load_character_variants(&conn, true)?,
        })
    }

    pub fn get_effect(&self, id: i64) -> Result<Effect> {
        let conn = self.connect()?;
        let mut effect = conn
            .query_row(
                "SELECT id, name, fps, width, height, frame_count, format, content_hash, tags, notes,
                        favorite, category, subtype, group_name, created_at, updated_at, deleted_at
                 FROM effects WHERE id = ?1",
                [id],
                map_effect_row,
            )
            .optional()?
            .ok_or(CoreError::EffectNotFound)?;
        effect.frames = frames_for(&conn, effect.id)?;
        Ok(effect)
    }

    pub fn frame_paths(&self, id: i64) -> Result<Vec<PathBuf>> {
        let effect = self.get_effect(id)?;
        effect
            .frames
            .iter()
            .map(|frame| self.blob_path(&frame.blob_hash))
            .collect()
    }

    pub fn update_effect(&self, id: i64, patch: EffectPatch) -> Result<()> {
        let current = self.get_effect(id)?;
        let name = patch.name.unwrap_or(current.name).trim().to_string();
        if name.is_empty() {
            return Err(CoreError::InvalidImport("特效名称不能为空。".into()));
        }
        let fps = patch.fps.unwrap_or(current.fps);
        validate_fps(fps)?;
        let tags = patch
            .tags
            .unwrap_or(current.tags)
            .into_iter()
            .map(|tag| tag.trim().to_string())
            .filter(|tag| !tag.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let notes = patch.notes.unwrap_or(current.notes);
        let favorite = patch.favorite.unwrap_or(current.favorite);
        let category = patch.category.unwrap_or(current.category);
        let requested_subtype = patch
            .subtype
            .unwrap_or_else(|| current.subtype.unwrap_or_default());
        let requested_group = patch.group_name.unwrap_or(current.group_name);
        let (subtype, group_name) =
            normalize_classification(category, &requested_subtype, &requested_group);
        let conn = self.connect()?;
        conn.execute(
            "UPDATE effects SET name=?1, fps=?2, tags=?3, notes=?4, favorite=?5,
                                category=?6, subtype=?7, group_name=?8, updated_at=?9
             WHERE id=?10",
            params![
                name,
                fps,
                serde_json::to_string(&tags)?,
                notes,
                favorite as i64,
                category.as_str(),
                subtype,
                group_name,
                now_ms(),
                id
            ],
        )?;
        Ok(())
    }

    /// Copies and validates all frames, saves immutable blobs, and commits the catalog row last.
    pub fn import_effect(&self, request: ImportRequest) -> Result<Effect> {
        let name = request.name.trim();
        if name.is_empty() {
            return Err(CoreError::InvalidImport("特效名称不能为空。".into()));
        }
        validate_fps(request.fps)?;
        if request.group.frames.is_empty() {
            return Err(CoreError::InvalidImport("至少需要一张帧图片。".into()));
        }
        if request.group.has_blocking_issue() {
            return Err(CoreError::InvalidImport(
                "该组仍有重复帧号、混合格式、混合尺寸或不可读文件。".into(),
            ));
        }
        if request.group.has_missing_frames() && !request.confirm_gaps {
            return Err(CoreError::InvalidImport(
                "该组存在缺号，需要明确确认后才能导入。".into(),
            ));
        }
        // Recompute from the frames that will actually be imported.
        let issues = inspect_group(&request.group.frames);
        if issues.iter().any(crate::GroupIssue::is_blocking) {
            return Err(CoreError::InvalidImport("导入前校验未通过。".into()));
        }
        let first = &request.group.frames[0];
        let width = first.width;
        let height = first.height;
        let format = first.extension.clone();
        if width == 0 || height == 0 {
            return Err(CoreError::InvalidImport("帧图片尺寸不能为零。".into()));
        }

        let staging_dir = self.sfx_dir().join("staging");
        let mut staged = Vec::<(PathBuf, String, u64)>::new();
        let import_token = format!(
            "{}-{}-{}",
            std::process::id(),
            now_ms(),
            STAGING_COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let prepare_result = (|| -> Result<()> {
            for (position, source) in request.group.frames.iter().enumerate() {
                if source.format() != format || source.width != width || source.height != height {
                    return Err(CoreError::InvalidImport(format!(
                        "第 {} 帧的格式或尺寸与首帧不一致。",
                        position + 1
                    )));
                }
                let decoded = image::open(&source.path)
                    .map_err(|err| CoreError::Image(format!("{}：{err}", source.path.display())))?;
                if decoded.width() != width || decoded.height() != height {
                    return Err(CoreError::InvalidImport(format!(
                        "{} 的实际尺寸与文件头不一致。",
                        source.path.display()
                    )));
                }
                let staged_path = staging_dir.join(format!("{import_token}-{position:06}.part"));
                fs::copy(&source.path, &staged_path)?;
                let (hash, size) = hash_file(&staged_path)?;
                if size == 0 {
                    return Err(CoreError::InvalidImport(format!(
                        "{} 是空文件。",
                        source.path.display()
                    )));
                }
                staged.push((staged_path, hash, size));
            }
            Ok(())
        })();
        if let Err(error) = prepare_result {
            for (path, _, _) in &staged {
                let _ = fs::remove_file(path);
            }
            return Err(error);
        }

        let mut created_blobs = Vec::new();
        for (staged_path, hash, _) in &staged {
            let destination = self.blob_path(hash)?;
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            if destination.exists() {
                fs::remove_file(staged_path)?;
            } else {
                fs::rename(staged_path, &destination)?;
                created_blobs.push(destination);
            }
        }

        let mut content_hasher = Sha256::new();
        content_hasher.update(b"SequenceFX effect v1\0");
        content_hasher.update(width.to_le_bytes());
        content_hasher.update(height.to_le_bytes());
        content_hasher.update((staged.len() as u64).to_le_bytes());
        for (_, hash, size) in &staged {
            content_hasher.update(hash.as_bytes());
            content_hasher.update(size.to_le_bytes());
        }
        let content_hash = hex::encode(content_hasher.finalize());
        let tags = request
            .tags
            .into_iter()
            .map(|tag| tag.trim().to_string())
            .filter(|tag| !tag.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let timestamp = now_ms();
        let mut conn = self.connect()?;
        let transaction = conn.transaction()?;
        for (_, hash, size) in &staged {
            transaction.execute(
                "INSERT OR IGNORE INTO blobs(hash, byte_size, created_at) VALUES(?1, ?2, ?3)",
                params![hash, *size as i64, timestamp],
            )?;
        }
        let write_result = transaction.execute(
            "INSERT INTO effects(name, fps, width, height, frame_count, format, content_hash,
                                 tags, notes, favorite, created_at, updated_at, deleted_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10, ?10, NULL)",
            params![
                name,
                request.fps,
                width,
                height,
                staged.len() as i64,
                format,
                content_hash,
                serde_json::to_string(&tags)?,
                request.notes.trim(),
                timestamp
            ],
        );
        if let Err(error) = write_result {
            drop(transaction);
            for blob in created_blobs {
                let _ = fs::remove_file(blob);
            }
            return Err(error.into());
        }
        let effect_id = transaction.last_insert_rowid();
        for (position, (source, (_, hash, size))) in
            request.group.frames.iter().zip(staged.iter()).enumerate()
        {
            transaction.execute(
                "INSERT INTO effect_frames(effect_id, position, blob_hash, original_name, extension,
                                           width, height, byte_size)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    effect_id,
                    position as i64,
                    hash,
                    source.original_name,
                    source.extension,
                    source.width,
                    source.height,
                    *size as i64
                ],
            )?;
        }
        transaction.commit()?;
        self.get_effect(effect_id)
    }

    pub fn move_to_trash(&self, id: i64) -> Result<()> {
        let conn = self.connect()?;
        let changed = conn.execute(
            "UPDATE effects SET deleted_at=?1, updated_at=?1 WHERE id=?2 AND deleted_at IS NULL",
            params![now_ms(), id],
        )?;
        if changed == 0 {
            return Err(CoreError::EffectNotFound);
        }
        Ok(())
    }

    pub fn restore_from_trash(&self, id: i64) -> Result<()> {
        let conn = self.connect()?;
        let changed = conn.execute(
            "UPDATE effects SET deleted_at=NULL, updated_at=?1 WHERE id=?2 AND deleted_at IS NOT NULL",
            params![now_ms(), id],
        )?;
        if changed == 0 {
            return Err(CoreError::EffectNotFound);
        }
        Ok(())
    }

    /// Permanently removes a catalog entry and then any blobs no longer referenced.
    pub fn purge_effect(&self, id: i64) -> Result<()> {
        if self.purge_effects(&[id])? == 0 {
            return Err(CoreError::EffectNotFound);
        }
        Ok(())
    }

    /// Permanently removes several effects in one transaction and scans blob storage once.
    pub fn purge_effects(&self, ids: &[i64]) -> Result<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        let mut conn = self.connect()?;
        let transaction = conn.transaction()?;
        let mut hashes = BTreeSet::new();
        let mut removed = 0usize;
        for id in ids {
            {
                let mut statement = transaction
                    .prepare("SELECT DISTINCT blob_hash FROM effect_frames WHERE effect_id=?1")?;
                let found = statement
                    .query_map([id], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                hashes.extend(found);
            }
            removed += transaction.execute("DELETE FROM effects WHERE id=?1", [id])?;
        }
        for hash in hashes {
            let referenced: i64 = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM effect_frames WHERE blob_hash=?1)",
                [&hash],
                |row| row.get(0),
            )?;
            if referenced == 0 {
                transaction.execute("DELETE FROM blobs WHERE hash=?1", [&hash])?;
            }
        }
        transaction.commit()?;
        if removed > 0 {
            self.remove_unreferenced_blob_files()?;
        }
        Ok(removed)
    }

    pub fn empty_trash(&self) -> Result<usize> {
        let ids = self
            .list_trash()?
            .into_iter()
            .map(|effect| effect.id)
            .collect::<Vec<_>>();
        let mut count = self.purge_effects(&ids)?;
        for project in self.list_trashed_fla_projects()? {
            self.purge_fla_project(project.id)?;
            count += 1;
        }
        for background in self.list_trashed_backgrounds()? {
            self.purge_background(background.id)?;
            count += 1;
        }
        for pack in self.list_trashed_expression_packs()? {
            self.purge_expression_pack(pack.id)?;
            count += 1;
        }
        for variant in self.list_trashed_character_variants()? {
            self.purge_character_variant(variant.id)?;
            count += 1;
        }
        Ok(count)
    }

    fn remove_unreferenced_blob_files(&self) -> Result<()> {
        let conn = self.connect()?;
        let referenced = {
            let mut statement = conn.prepare("SELECT hash FROM blobs")?;
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<BTreeSet<_>>>()?
        };
        let blobs_root = self.sfx_dir().join("blobs");
        if !blobs_root.exists() {
            return Ok(());
        }
        for bucket in fs::read_dir(&blobs_root)? {
            let bucket = bucket?;
            if !bucket.file_type()?.is_dir() {
                continue;
            }
            for entry in fs::read_dir(bucket.path())? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().to_string();
                if !referenced.contains(&name) {
                    let _ = fs::remove_file(entry.path());
                }
            }
            if fs::read_dir(bucket.path())?.next().is_none() {
                let _ = fs::remove_dir(bucket.path());
            }
        }
        Ok(())
    }

    /// Produces a temporary, numbered byte-for-byte sequence for the Animate CEP bridge.
    pub fn materialize_for_animate(&self, id: i64) -> Result<MaterializedEffect> {
        let effect = self.get_effect(id)?;
        if effect.deleted_at.is_some() {
            return Err(CoreError::EffectNotFound);
        }
        let directory = self.cache_dir(effect.id, &effect.content_hash)?;
        if directory.exists() {
            fs::remove_dir_all(&directory)?;
        }
        fs::create_dir_all(&directory)?;
        let digits = effect.frame_count.max(1).ilog10() as usize + 1;
        let mut paths = Vec::with_capacity(effect.frame_count);
        for (index, frame) in effect.frames.iter().enumerate() {
            // Content-derived names prevent Animate's "Resolve Library Conflict" prompt when
            // different effects share a display name (for example several "龙序列帧" assets).
            let filename = format!(
                "sfx_{}_{:0width$}.{}",
                &effect.content_hash[..12],
                index + 1,
                frame.extension,
                width = digits.max(4)
            );
            let destination = directory.join(filename);
            let source = self.blob_path(&frame.blob_hash)?;
            // Blob and cache live in the same library directory. A hard link avoids copying
            // multi-megabyte frames while keeping an ordinary file name for Animate to import.
            if fs::hard_link(&source, &destination).is_err() {
                fs::copy(source, &destination)?;
            }
            paths.push(destination);
        }
        Ok(MaterializedEffect {
            effect_id: effect.id,
            content_hash: effect.content_hash,
            fps: effect.fps,
            width: effect.width,
            height: effect.height,
            frame_count: effect.frame_count,
            directory,
            frames: paths,
        })
    }

    /// Returns a cached, alpha-preserving PNG data URL of the first frame for the CEP panel.
    ///
    /// Thumbnails live under the regenerable cache and never alter source frames.
    pub fn thumbnail_data_url(&self, id: i64, max_side: u32) -> Result<String> {
        let effect = self.get_effect(id)?;
        self.effect_thumbnail_data_url(&effect, max_side)
    }

    /// Same as [`Self::thumbnail_data_url`] for an already-loaded effect, avoiding a second query.
    pub fn effect_thumbnail_data_url(&self, effect: &Effect, max_side: u32) -> Result<String> {
        if effect.deleted_at.is_some() {
            return Err(CoreError::EffectNotFound);
        }
        let first = effect.frames.first().ok_or(CoreError::EffectNotFound)?;
        let max_side = max_side.clamp(64, 512);
        let cache_dir = self.sfx_dir().join("cache").join("thumbnails");
        fs::create_dir_all(&cache_dir)?;
        let cache_path = cache_dir.join(format!("{}-{max_side}.png", effect.content_hash));
        let bytes = if cache_path.is_file() {
            fs::read(&cache_path)?
        } else {
            let thumbnail = crate::decode_preview(&self.blob_path(&first.blob_hash)?, max_side)?;
            let mut encoded = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(thumbnail)
                .write_to(&mut encoded, image::ImageFormat::Png)
                .map_err(|error| CoreError::Image(error.to_string()))?;
            let bytes = encoded.into_inner();
            let temporary = cache_dir.join(format!(
                "{}-{max_side}-{}-{}.tmp",
                effect.content_hash,
                std::process::id(),
                STAGING_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            fs::write(&temporary, &bytes)?;
            fs::rename(&temporary, &cache_path)?;
            bytes
        };
        Ok(format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ))
    }

    /// Offline-indexes a FLA project without modifying it. Source actions stay linked to the
    /// original project path; no vector or bitmap assets are copied into the library.
    pub fn index_fla_project(&self, path: &Path) -> Result<FlaProject> {
        let path = fs::canonicalize(path)?;
        let parsed = crate::parse_fla(&path)?;
        let metadata = fs::metadata(&path)?;
        let modified_at = metadata
            .modified()
            .ok()
            .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
            .map(|value| value.as_secs() as i64)
            .unwrap_or(0);
        let timestamp = now_ms();
        let mut conn = self.connect()?;
        let transaction = conn.transaction()?;
        transaction.execute(
            "INSERT INTO fla_projects(path, name, character_name, file_size, modified_at,
                                      indexed_at, deleted_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, NULL)
             ON CONFLICT(path) DO UPDATE SET
                name=excluded.name,
                character_name=excluded.character_name,
                file_size=excluded.file_size,
                modified_at=excluded.modified_at,
                indexed_at=excluded.indexed_at,
                deleted_at=NULL",
            params![
                path.to_string_lossy(),
                parsed.project_name,
                parsed.character_name,
                metadata.len() as i64,
                modified_at,
                timestamp
            ],
        )?;
        let project_id: i64 = transaction.query_row(
            "SELECT id FROM fla_projects WHERE path=?1",
            [path.to_string_lossy().as_ref()],
            |row| row.get(0),
        )?;
        transaction.execute("DELETE FROM fla_actions WHERE project_id=?1", [project_id])?;
        for (ordinal, action) in parsed.actions.iter().enumerate() {
            transaction.execute(
                "INSERT INTO fla_actions(project_id, symbol_name, action_name, subtype,
                                         frame_count, ordinal)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    project_id,
                    action.symbol_name,
                    action.action_name,
                    action.subtype,
                    action.frame_count as i64,
                    ordinal as i64
                ],
            )?;
        }
        transaction.commit()?;
        self.get_fla_project_internal(project_id)
    }

    pub fn list_fla_projects(&self) -> Result<Vec<FlaProject>> {
        self.list_fla_projects_internal(false)
    }

    pub fn list_trashed_fla_projects(&self) -> Result<Vec<FlaProject>> {
        self.list_fla_projects_internal(true)
    }

    fn list_fla_projects_internal(&self, deleted: bool) -> Result<Vec<FlaProject>> {
        let conn = self.connect()?;
        load_fla_projects(&conn, deleted)
    }

    fn get_fla_project_internal(&self, id: i64) -> Result<FlaProject> {
        let conn = self.connect()?;
        let mut project = conn
            .query_row(
                "SELECT id, path, name, character_name, file_size, modified_at, indexed_at, deleted_at
                 FROM fla_projects WHERE id=?1",
                [id],
                map_fla_project_row,
            )
            .optional()?
            .ok_or(CoreError::EffectNotFound)?;
        let mut statement = conn.prepare(
            "SELECT id, project_id, symbol_name, action_name, subtype, frame_count
             FROM fla_actions WHERE project_id=?1 ORDER BY ordinal, id",
        )?;
        project.actions = statement
            .query_map([id], map_fla_action_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(project)
    }

    pub fn move_fla_project_to_trash(&self, id: i64) -> Result<()> {
        let conn = self.connect()?;
        let changed = conn.execute(
            "UPDATE fla_projects SET deleted_at=?1 WHERE id=?2 AND deleted_at IS NULL",
            params![now_ms(), id],
        )?;
        if changed == 0 {
            return Err(CoreError::EffectNotFound);
        }
        Ok(())
    }

    pub fn restore_fla_project(&self, id: i64) -> Result<()> {
        let conn = self.connect()?;
        let changed = conn.execute(
            "UPDATE fla_projects SET deleted_at=NULL WHERE id=?1 AND deleted_at IS NOT NULL",
            [id],
        )?;
        if changed == 0 {
            return Err(CoreError::EffectNotFound);
        }
        Ok(())
    }

    /// Removes only the catalog record. The source FLA is never deleted or moved.
    pub fn purge_fla_project(&self, id: i64) -> Result<()> {
        let conn = self.connect()?;
        let changed = conn.execute("DELETE FROM fla_projects WHERE id=?1", [id])?;
        if changed == 0 {
            return Err(CoreError::EffectNotFound);
        }
        Ok(())
    }

    /// Indexes every graphic/movie-clip symbol in an expression FLA. The source remains read-only.
    pub fn index_expression_pack(&self, path: &Path) -> Result<ExpressionPack> {
        let path = fs::canonicalize(path)?;
        let parsed = crate::parse_expression_pack(&path)?;
        let metadata = fs::metadata(&path)?;
        let modified_at = metadata
            .modified()
            .ok()
            .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
            .map(|value| value.as_secs() as i64)
            .unwrap_or(0);
        let timestamp = now_ms();
        let mut conn = self.connect()?;
        let transaction = conn.transaction()?;
        transaction.execute(
            "INSERT INTO expression_packs(path, name, file_size, modified_at, indexed_at, deleted_at)
             VALUES(?1, ?2, ?3, ?4, ?5, NULL)
             ON CONFLICT(path) DO UPDATE SET
                name=excluded.name, file_size=excluded.file_size, modified_at=excluded.modified_at,
                indexed_at=excluded.indexed_at, deleted_at=NULL",
            params![
                path.to_string_lossy(),
                parsed.name,
                metadata.len() as i64,
                modified_at,
                timestamp
            ],
        )?;
        let pack_id: i64 = transaction.query_row(
            "SELECT id FROM expression_packs WHERE path=?1",
            [path.to_string_lossy().as_ref()],
            |row| row.get(0),
        )?;
        transaction.execute("DELETE FROM expression_items WHERE pack_id=?1", [pack_id])?;
        for (ordinal, item) in parsed.items.iter().enumerate() {
            transaction.execute(
                "INSERT INTO expression_items(pack_id, symbol_name, display_name, subtype,
                                             frame_count, suggested, ordinal)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    pack_id,
                    item.symbol_name,
                    item.display_name,
                    item.subtype,
                    item.frame_count as i64,
                    item.suggested as i64,
                    ordinal as i64
                ],
            )?;
        }
        transaction.commit()?;
        self.get_expression_pack_internal(pack_id)
    }

    pub fn list_expression_packs(&self) -> Result<Vec<ExpressionPack>> {
        self.list_expression_packs_internal(false)
    }

    pub fn list_trashed_expression_packs(&self) -> Result<Vec<ExpressionPack>> {
        self.list_expression_packs_internal(true)
    }

    fn list_expression_packs_internal(&self, deleted: bool) -> Result<Vec<ExpressionPack>> {
        let conn = self.connect()?;
        load_expression_packs(&conn, deleted)
    }

    fn get_expression_pack_internal(&self, id: i64) -> Result<ExpressionPack> {
        let conn = self.connect()?;
        get_expression_pack_on(&conn, id)
    }

    pub fn move_expression_pack_to_trash(&self, id: i64) -> Result<()> {
        let conn = self.connect()?;
        let changed = conn.execute(
            "UPDATE expression_packs SET deleted_at=?1 WHERE id=?2 AND deleted_at IS NULL",
            params![now_ms(), id],
        )?;
        if changed == 0 {
            return Err(CoreError::EffectNotFound);
        }
        Ok(())
    }

    pub fn restore_expression_pack(&self, id: i64) -> Result<()> {
        let conn = self.connect()?;
        let changed = conn.execute(
            "UPDATE expression_packs SET deleted_at=NULL WHERE id=?1 AND deleted_at IS NOT NULL",
            [id],
        )?;
        if changed == 0 {
            return Err(CoreError::EffectNotFound);
        }
        Ok(())
    }

    pub fn purge_expression_pack(&self, id: i64) -> Result<()> {
        let conn = self.connect()?;
        conn.execute(
            "DELETE FROM animate_tasks WHERE kind='expression_preview' AND target_id IN
                (SELECT id FROM expression_items WHERE pack_id=?1)",
            [id],
        )?;
        let changed = conn.execute("DELETE FROM expression_packs WHERE id=?1", [id])?;
        if changed == 0 {
            return Err(CoreError::EffectNotFound);
        }
        conn.execute(
            "UPDATE character_variants SET preview_status='failed',
                preview_error='来源表情包索引已移除', updated_at=?1
             WHERE expression_item_id IS NULL AND deleted_at IS NULL
                AND preview_status IN ('queued','rendering')",
            [now_ms()],
        )?;
        Ok(())
    }

    /// Adds background images by reference. Files and directories are never copied or modified.
    pub fn add_background_sources(&self, inputs: &[PathBuf]) -> Result<usize> {
        let files = crate::scan_inputs(inputs)?;
        let conn = self.connect()?;
        let timestamp = now_ms();
        let mut changed = 0usize;
        for file in files {
            let canonical = fs::canonicalize(&file)?;
            let stem = canonical
                .file_stem()
                .and_then(|value| value.to_str())
                .unwrap_or("背景");
            let name = clean_background_name(stem);
            let parent_name = canonical
                .parent()
                .and_then(|parent| parent.file_name())
                .and_then(|value| value.to_str())
                .unwrap_or("");
            let group_name = if parent_name.is_empty() || parent_name == "背景图" {
                name.clone()
            } else {
                parent_name.to_string()
            };
            changed += conn.execute(
                "INSERT INTO background_assets(path, name, subtype, group_name, favorite, notes,
                                               created_at, updated_at, deleted_at)
                 VALUES(?1, ?2, 'scene', ?3, 0, '', ?4, ?4, NULL)
                 ON CONFLICT(path) DO UPDATE SET deleted_at=NULL, updated_at=excluded.updated_at",
                params![canonical.to_string_lossy(), name, group_name, timestamp],
            )?;
        }
        Ok(changed)
    }

    pub fn list_backgrounds(&self) -> Result<Vec<BackgroundAsset>> {
        self.list_backgrounds_internal(false)
    }

    pub fn list_trashed_backgrounds(&self) -> Result<Vec<BackgroundAsset>> {
        self.list_backgrounds_internal(true)
    }

    fn list_backgrounds_internal(&self, deleted: bool) -> Result<Vec<BackgroundAsset>> {
        let conn = self.connect()?;
        load_backgrounds(&conn, deleted)
    }

    pub fn update_background(&self, id: i64, patch: BackgroundPatch) -> Result<()> {
        let conn = self.connect()?;
        let current = conn
            .query_row(
                "SELECT name, subtype, group_name, favorite, notes
                 FROM background_assets WHERE id=?1",
                [id],
                |row| {
                    Ok(BackgroundAsset {
                        id,
                        path: PathBuf::new(),
                        name: row.get(0)?,
                        subtype: row.get(1)?,
                        group_name: row.get(2)?,
                        favorite: row.get::<_, i64>(3)? != 0,
                        notes: row.get(4)?,
                        created_at: 0,
                        updated_at: 0,
                        deleted_at: None,
                    })
                },
            )
            .optional()?
            .ok_or(CoreError::EffectNotFound)?;
        let name = patch.name.unwrap_or(current.name).trim().to_string();
        if name.is_empty() {
            return Err(CoreError::InvalidImport("背景名称不能为空。".into()));
        }
        let requested_subtype = patch.subtype.unwrap_or(current.subtype);
        let requested_group = patch.group_name.unwrap_or(current.group_name);
        let (subtype, group_name) = normalize_classification(
            AssetCategory::Background,
            &requested_subtype,
            &requested_group,
        );
        let favorite = patch.favorite.unwrap_or(current.favorite);
        let notes = patch.notes.unwrap_or(current.notes);
        conn.execute(
            "UPDATE background_assets SET name=?1, subtype=?2, group_name=?3, favorite=?4,
                                          notes=?5, updated_at=?6 WHERE id=?7",
            params![
                name,
                subtype.unwrap_or_else(|| "scene".into()),
                group_name,
                favorite as i64,
                notes,
                now_ms(),
                id
            ],
        )?;
        Ok(())
    }

    pub fn move_background_to_trash(&self, id: i64) -> Result<()> {
        let conn = self.connect()?;
        let changed = conn.execute(
            "UPDATE background_assets SET deleted_at=?1, updated_at=?1
             WHERE id=?2 AND deleted_at IS NULL",
            params![now_ms(), id],
        )?;
        if changed == 0 {
            return Err(CoreError::EffectNotFound);
        }
        Ok(())
    }

    pub fn restore_background(&self, id: i64) -> Result<()> {
        let conn = self.connect()?;
        let changed = conn.execute(
            "UPDATE background_assets SET deleted_at=NULL, updated_at=?1
             WHERE id=?2 AND deleted_at IS NOT NULL",
            params![now_ms(), id],
        )?;
        if changed == 0 {
            return Err(CoreError::EffectNotFound);
        }
        Ok(())
    }

    /// Removes only the background index record. The source image is never deleted.
    pub fn purge_background(&self, id: i64) -> Result<()> {
        let conn = self.connect()?;
        let changed = conn.execute("DELETE FROM background_assets WHERE id=?1", [id])?;
        if changed == 0 {
            return Err(CoreError::EffectNotFound);
        }
        Ok(())
    }

    /// Queues Animate to render real transparent frames for every recommended expression.
    pub fn queue_expression_previews(&self, pack_id: i64) -> Result<usize> {
        let mut conn = self.connect()?;
        let transaction = conn.transaction()?;
        let source: String = transaction
            .query_row(
                "SELECT path FROM expression_packs WHERE id=?1 AND deleted_at IS NULL",
                [pack_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(CoreError::EffectNotFound)?;
        let items = {
            let mut statement = transaction.prepare(
                "SELECT id FROM expression_items
                 WHERE pack_id=?1 AND suggested=1 AND preview_status='missing'",
            )?;
            statement
                .query_map([pack_id], |row| row.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let timestamp = now_ms();
        for item_id in &items {
            transaction.execute(
                "INSERT INTO animate_tasks(kind, target_id, source_path, status, error, created_at, updated_at)
                 VALUES('expression_preview', ?1, ?2, 'queued', '', ?3, ?3)
                 ON CONFLICT(kind, target_id) DO UPDATE SET
                    source_path=excluded.source_path, status='queued', error='',
                    updated_at=excluded.updated_at",
                params![item_id, source, timestamp],
            )?;
            transaction.execute(
                "UPDATE expression_items SET preview_status='queued', preview_error='' WHERE id=?1",
                [item_id],
            )?;
        }
        transaction.commit()?;
        Ok(items.len())
    }

    pub fn expression_preview_paths(&self, item_id: i64) -> Result<Vec<PathBuf>> {
        let conn = self.connect()?;
        let status: String = conn.query_row(
            "SELECT preview_status FROM expression_items WHERE id=?1",
            [item_id],
            |row| row.get(0),
        )?;
        if status != "ready" {
            return Ok(Vec::new());
        }
        collect_preview_files(
            &self
                .sfx_dir()
                .join("cache")
                .join("expression-previews")
                .join(item_id.to_string()),
        )
    }

    pub fn variant_preview_paths(&self, variant_id: i64) -> Result<Vec<PathBuf>> {
        let conn = self.connect()?;
        let status: String = conn.query_row(
            "SELECT preview_status FROM character_variants WHERE id=?1",
            [variant_id],
            |row| row.get(0),
        )?;
        if status != "ready" {
            return Ok(Vec::new());
        }
        collect_preview_files(
            &self
                .sfx_dir()
                .join("cache")
                .join("variant-previews")
                .join(variant_id.to_string()),
        )
    }

    pub fn variant_thumbnail_data_url(&self, variant_id: i64) -> Result<String> {
        let path = self
            .variant_preview_paths(variant_id)?
            .into_iter()
            .next()
            .ok_or(CoreError::EffectNotFound)?;
        let bytes = fs::read(path)?;
        Ok(format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ))
    }

    /// Finds one existing master by matching nested action references to indexed expressions.
    pub fn find_composition_placeholder(
        &self,
        project_id: i64,
        action_symbol: &str,
    ) -> Result<Option<String>> {
        let project = self.get_fla_project_internal(project_id)?;
        let referenced = crate::action_symbol_references(&project.path, action_symbol)?;
        let conn = self.connect()?;
        let expressions = {
            let mut statement = conn.prepare(
                "SELECT symbol_name FROM expression_items
                 WHERE suggested=1 AND pack_id IN
                    (SELECT id FROM expression_packs WHERE deleted_at IS NULL)",
            )?;
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        if let Some(matched) = referenced.iter().find(|reference| {
            expressions.iter().any(|expression| {
                expression == *reference
                    || expression.rsplit('/').next() == reference.rsplit('/').next()
            })
        }) {
            return Ok(Some(matched.clone()));
        }
        // A reusable master often carries its own placeholder symbol while expressions are
        // authored in other packs. The nested instance itself is still an explicit slot.
        Ok(referenced.into_iter().next())
    }

    pub fn create_character_template(
        &self,
        project_id: i64,
        action_symbol: &str,
    ) -> Result<CharacterTemplate> {
        let placeholder = self
            .find_composition_placeholder(project_id, action_symbol)?
            .ok_or_else(|| CoreError::Fla("该动作中没有找到已索引的表情占位元件。".into()))?;
        let project = self.get_fla_project_internal(project_id)?;
        let parsed = crate::parse_composition_template(&project.path, action_symbol, &placeholder)?;
        let keyframes = parsed
            .keyframes
            .into_iter()
            .map(|frame| CompositionKeyframe {
                frame_index: frame.frame_index,
                above_count: frame.above_count,
                matrix: CompositionMatrix {
                    a: frame.a,
                    b: frame.b,
                    c: frame.c,
                    d: frame.d,
                    tx: frame.tx,
                    ty: frame.ty,
                },
            })
            .collect::<Vec<_>>();
        let action_name = project
            .actions
            .iter()
            .find(|action| action.symbol_name == action_symbol)
            .map(|action| action.action_name.clone())
            .unwrap_or_else(|| action_symbol.to_string());
        let name = format!("{} · {}", project.character_name, action_name);
        let keyframes_json =
            serde_json::to_string(&keyframes).map_err(|error| CoreError::Fla(error.to_string()))?;
        let conn = self.connect()?;
        if let Some(id) = conn
            .query_row(
                "SELECT id FROM character_templates
                 WHERE project_id=?1 AND action_symbol=?2 AND placeholder_symbol=?3",
                params![project_id, action_symbol, placeholder],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
        {
            conn.execute(
                "UPDATE character_templates SET source_path=?1, action_symbol=?2,
                    placeholder_symbol=?3, frame_count=?4, keyframes_json=?5,
                    placeholder_width=0, placeholder_height=0, placeholder_center_x=0,
                    placeholder_center_y=0 WHERE id=?6",
                params![
                    project.path.to_string_lossy(),
                    action_symbol,
                    placeholder,
                    parsed.frame_count as i64,
                    keyframes_json,
                    id
                ],
            )?;
            return self.get_character_template_internal(id);
        }
        conn.execute(
            "INSERT INTO character_templates(project_id, name, source_path, action_symbol,
                                               placeholder_symbol, frame_count, keyframes_json, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                project_id,
                name,
                project.path.to_string_lossy(),
                action_symbol,
                placeholder,
                parsed.frame_count as i64,
                keyframes_json,
                now_ms()
            ],
        )?;
        self.get_character_template_internal(conn.last_insert_rowid())
    }

    pub fn list_character_templates(&self) -> Result<Vec<CharacterTemplate>> {
        let conn = self.connect()?;
        load_character_templates(&conn)
    }

    /// Renames a reusable master and synchronizes the visible names and role groups of every
    /// product generated from it. Managed FLA symbol ids stay stable.
    pub fn rename_character_template(&self, template_id: i64, new_name: &str) -> Result<usize> {
        let new_name = new_name.trim();
        if new_name.is_empty() || new_name.chars().count() > 80 {
            return Err(CoreError::Fla(
                "母版名称不能为空，且不能超过 80 个字符。".into(),
            ));
        }
        if new_name.chars().any(char::is_control) {
            return Err(CoreError::Fla("母版名称包含无效控制字符。".into()));
        }
        let template = self.get_character_template_internal(template_id)?;
        let fallback_action = template
            .name
            .split_once('·')
            .map(|(_, action)| action.trim())
            .filter(|action| !action.is_empty())
            .unwrap_or(&template.action_symbol)
            .to_string();
        let (character, action) = template_display_parts(new_name, &fallback_action);
        let prefix = if action.is_empty() {
            character.clone()
        } else {
            format!("{character}_{action}")
        };
        let mut conn = self.connect()?;
        let transaction = conn.transaction()?;
        transaction.execute(
            "UPDATE character_templates SET name=?1 WHERE id=?2",
            params![new_name, template_id],
        )?;
        let variants = {
            let mut statement = transaction.prepare(
                "SELECT id, expression_name FROM character_variants WHERE template_id=?1",
            )?;
            statement
                .query_map([template_id], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let timestamp = now_ms();
        for (variant_id, expression_name) in &variants {
            transaction.execute(
                "UPDATE character_variants SET name=?1, character_name=?2, action_name=?3,
                    updated_at=?4 WHERE id=?5",
                params![
                    format!("{prefix}_{expression_name}"),
                    character,
                    action,
                    timestamp,
                    variant_id
                ],
            )?;
        }
        transaction.commit()?;
        Ok(variants.len())
    }

    /// Controls whether expressions are horizontally mirrored for future generations from this
    /// master. Existing managed FLA files remain unchanged until explicitly regenerated.
    pub fn set_character_template_mirror(&self, template_id: i64, mirror: bool) -> Result<()> {
        let changed = self.connect()?.execute(
            "UPDATE character_templates SET auto_orient_expressions=0, mirror_expression=?1
             WHERE id=?2",
            params![mirror as i64, template_id],
        )?;
        if changed == 0 {
            return Err(CoreError::EffectNotFound);
        }
        Ok(())
    }

    /// Selects automatic orientation comparison, forced forward, or forced horizontal mirror.
    pub fn set_character_template_orientation(
        &self,
        template_id: i64,
        auto_orient: bool,
        mirror: bool,
    ) -> Result<()> {
        let changed = self.connect()?.execute(
            "UPDATE character_templates
             SET auto_orient_expressions=?1, mirror_expression=?2 WHERE id=?3",
            params![auto_orient as i64, mirror as i64, template_id],
        )?;
        if changed == 0 {
            return Err(CoreError::EffectNotFound);
        }
        Ok(())
    }

    /// Rebuilds only the variants already generated from this master, so an orientation change
    /// is reflected in the role library without introducing unrelated expressions.
    pub fn rebuild_character_template_variants(&self, template_id: i64) -> Result<usize> {
        let template = self.get_character_template_internal(template_id)?;
        let mut conn = self.connect()?;
        let rows = {
            let mut statement = conn.prepare(
                "SELECT id, preview_status FROM character_variants
                 WHERE template_id=?1 AND deleted_at IS NULL ORDER BY id",
            )?;
            statement
                .query_map([template_id], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        if rows.is_empty() {
            return Ok(0);
        }
        let transaction = conn.transaction()?;
        let timestamp = now_ms();
        if template.placeholder_width <= 0.0 || template.placeholder_height <= 0.0 {
            transaction.execute(
                "INSERT INTO animate_tasks(kind, target_id, source_path, status, error, created_at, updated_at)
                 VALUES('template_calibrate', ?1, ?2, 'queued', '', ?3, ?3)
                 ON CONFLICT(kind, target_id) DO UPDATE SET status='queued', error='',
                    updated_at=excluded.updated_at
                 WHERE animate_tasks.status!='rendering'",
                params![
                    template.id,
                    template.source_path.to_string_lossy(),
                    timestamp
                ],
            )?;
        }
        let mut queued = 0usize;
        for (variant_id, preview_status) in rows {
            if matches!(preview_status.as_str(), "queued" | "rendering") {
                continue;
            }
            transaction.execute(
                "UPDATE character_variants SET preview_status='queued', preview_error='',
                    updated_at=?1 WHERE id=?2",
                params![timestamp, variant_id],
            )?;
            transaction.execute(
                "INSERT INTO animate_tasks(kind, target_id, source_path, status, error, created_at, updated_at)
                 VALUES('variant_generate', ?1, ?2, 'queued', '', ?3, ?3)
                 ON CONFLICT(kind, target_id) DO UPDATE SET source_path=excluded.source_path,
                    status='queued', error='', payload='', updated_at=excluded.updated_at",
                params![
                    variant_id,
                    template.source_path.to_string_lossy(),
                    timestamp
                ],
            )?;
            queued += 1;
        }
        transaction.commit()?;
        Ok(queued)
    }

    /// Rechecks ready products whose master is in automatic orientation mode. Only variants
    /// whose stored mirror flag disagrees with the conservative visual comparison are rebuilt.
    pub fn reconcile_auto_oriented_variants(&self) -> Result<usize> {
        let mut conn = self.connect()?;
        let rows = {
            let mut statement = conn.prepare(
                "SELECT variant.id, variant.template_id, variant.expression_item_id,
                        variant.mirror_expression, template.source_path
                 FROM character_variants variant
                 JOIN character_templates template ON template.id=variant.template_id
                 WHERE template.auto_orient_expressions=1
                    AND variant.deleted_at IS NULL
                    AND variant.expression_item_id IS NOT NULL
                    AND variant.preview_status='ready'
                 ORDER BY variant.id",
            )?;
            statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)? != 0,
                        row.get::<_, String>(4)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let transaction = conn.transaction()?;
        let timestamp = now_ms();
        let mut queued = 0usize;
        for (variant_id, template_id, item_id, stored_mirror, source_path) in rows {
            let expected =
                auto_mirror_expression(&self.sfx_dir(), template_id, item_id).unwrap_or(false);
            if expected == stored_mirror {
                continue;
            }
            transaction.execute(
                "UPDATE character_variants SET preview_status='queued', preview_error='',
                    mirror_expression=?1, updated_at=?2 WHERE id=?3",
                params![expected as i64, timestamp, variant_id],
            )?;
            transaction.execute(
                "INSERT INTO animate_tasks(kind, target_id, source_path, status, error, created_at, updated_at)
                 VALUES('variant_generate', ?1, ?2, 'queued', '', ?3, ?3)
                 ON CONFLICT(kind, target_id) DO UPDATE SET source_path=excluded.source_path,
                    status='queued', error='', payload='', updated_at=excluded.updated_at",
                params![variant_id, source_path, timestamp],
            )?;
            queued += 1;
        }
        transaction.commit()?;
        Ok(queued)
    }

    fn get_character_template_internal(&self, id: i64) -> Result<CharacterTemplate> {
        let conn = self.connect()?;
        conn.query_row(
            "SELECT id, project_id, name, source_path, action_symbol, placeholder_symbol,
                    frame_count, keyframes_json, created_at, placeholder_width,
                    placeholder_height, placeholder_center_x, placeholder_center_y,
                    auto_orient_expressions, mirror_expression
             FROM character_templates WHERE id=?1",
            [id],
            map_character_template_row,
        )
        .optional()?
        .ok_or(CoreError::EffectNotFound)
    }

    /// Creates recoverable managed FLA products and queues Animate composition for each expression.
    pub fn queue_character_variants(&self, template_id: i64, pack_id: i64) -> Result<usize> {
        let template = self.get_character_template_internal(template_id)?;
        let conn = self.connect()?;
        let _pack_name: String = conn
            .query_row(
                "SELECT name FROM expression_packs WHERE id=?1 AND deleted_at IS NULL",
                [pack_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(CoreError::EffectNotFound)?;
        let (source_action_name, action_subtype) = conn
            .query_row(
                "SELECT action_name, subtype FROM fla_actions
                 WHERE project_id=?1 AND symbol_name=?2",
                params![template.project_id, template.action_symbol],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
            .unwrap_or_else(|| (template.action_symbol.clone(), "dynamic_action".into()));
        let items = {
            let mut statement = conn.prepare(
                "SELECT id, symbol_name, display_name, subtype, frame_count, preview_status
                 FROM expression_items WHERE pack_id=?1 AND suggested=1
                    AND preview_status='ready' ORDER BY ordinal, id",
            )?;
            statement
                .query_map([pack_id], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, i64>(4)?.max(0) as u32,
                        row.get::<_, String>(5)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let (character, action_name) = template_display_parts(&template.name, &source_action_name);
        let initial_mirror = !template.auto_orient_expressions && template.mirror_expression;
        let mut conn = conn;
        if items.is_empty() {
            return Err(CoreError::Fla(
                "这个表情包还没有通过筛选且预览成功的可用表情。请先生成真实预览。".into(),
            ));
        }
        let transaction = conn.transaction()?;
        let timestamp = now_ms();
        if template.placeholder_width <= 0.0 || template.placeholder_height <= 0.0 {
            transaction.execute(
                "INSERT INTO animate_tasks(kind, target_id, source_path, status, error, created_at, updated_at)
                 VALUES('template_calibrate', ?1, ?2, 'queued', '', ?3, ?3)
                 ON CONFLICT(kind, target_id) DO UPDATE SET status='queued', error='',
                    updated_at=excluded.updated_at
                 WHERE animate_tasks.status!='rendering'",
                params![
                    template_id,
                    template.source_path.to_string_lossy(),
                    timestamp
                ],
            )?;
        }
        let mut queued = 0usize;
        let mut seen_symbols = std::collections::HashSet::<String>::new();
        for (item_id, expression_symbol, expression_name, _expression_subtype, _, _) in items {
            if !seen_symbols.insert(expression_symbol.clone()) {
                continue;
            }
            let existing = transaction
                .query_row(
                    "SELECT id, preview_status, output_path, deleted_at FROM character_variants
                     WHERE template_id=?1 AND expression_symbol=?2
                     ORDER BY CASE WHEN deleted_at IS NULL THEN 0 ELSE 1 END, id DESC LIMIT 1",
                    params![template_id, expression_symbol],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, Option<i64>>(3)?,
                        ))
                    },
                )
                .optional()?;
            if let Some((existing_id, status, output_path, was_deleted)) = existing {
                if matches!(status.as_str(), "queued" | "rendering") {
                    continue;
                }
                let output = PathBuf::from(output_path);
                if was_deleted.is_none() && status == "ready" && output.is_file() {
                    // Incremental generation: completed products are kept untouched. This also
                    // preserves manual adjustments made in Animate.
                    continue;
                }
                if was_deleted.is_none() && status == "failed" && output.is_file() {
                    let latest_kind = transaction
                        .query_row(
                            "SELECT kind FROM animate_tasks
                             WHERE target_id=?1 AND kind IN ('variant_generate','variant_preview')
                             ORDER BY updated_at DESC, id DESC LIMIT 1",
                            [existing_id],
                            |row| row.get::<_, String>(0),
                        )
                        .optional()?;
                    if latest_kind.as_deref() == Some("variant_preview") {
                        transaction.execute(
                            "UPDATE character_variants SET preview_status='queued',
                                preview_error='', updated_at=?1 WHERE id=?2",
                            params![timestamp, existing_id],
                        )?;
                        transaction.execute(
                            "INSERT INTO animate_tasks(kind, target_id, source_path, status, error, created_at, updated_at)
                             VALUES('variant_preview', ?1, ?2, 'queued', '', ?3, ?3)
                             ON CONFLICT(kind, target_id) DO UPDATE SET
                                source_path=excluded.source_path, status='queued', error='',
                                updated_at=excluded.updated_at",
                            params![
                                existing_id,
                                output.to_string_lossy(),
                                timestamp
                            ],
                        )?;
                        queued += 1;
                        continue;
                    }
                }
                // Rebuild the same managed record in place. This updates expressions after a
                // corrected master and reuses a matching recycle-bin record instead of creating
                // duplicate visible cards.
                let managed_root = self.sfx_dir().join("variants");
                if output.parent().and_then(Path::parent) == Some(managed_root.as_path())
                    && output.is_file()
                {
                    fs::remove_file(&output)?;
                }
                let preview_root = self.sfx_dir().join("cache").join("variant-previews");
                let preview_dir = preview_root.join(existing_id.to_string());
                if preview_dir.parent() == Some(preview_root.as_path()) && preview_dir.exists() {
                    fs::remove_dir_all(&preview_dir)?;
                }
                transaction.execute(
                    "UPDATE character_variants SET preview_status='queued', preview_error='',
                        deleted_at=NULL, mirror_expression=?1, updated_at=?2 WHERE id=?3",
                    params![initial_mirror as i64, timestamp, existing_id],
                )?;
                transaction.execute(
                    "INSERT INTO animate_tasks(kind, target_id, source_path, status, error, created_at, updated_at)
                     VALUES('variant_generate', ?1, ?2, 'queued', '', ?3, ?3)
                     ON CONFLICT(kind, target_id) DO UPDATE SET status='queued', error='',
                        payload='', updated_at=excluded.updated_at",
                    params![
                        existing_id,
                        template.source_path.to_string_lossy(),
                        timestamp
                    ],
                )?;
                queued += 1;
                continue;
            }
            let name = format!("{character}_{action_name}_{expression_name}");
            let symbol_name = safe_file_stem(&name);
            transaction.execute(
                "INSERT INTO character_variants(template_id, expression_item_id, name,
                    character_name, action_name, expression_name, expression_symbol, symbol_name,
                    output_path, frame_count, subtype, mirror_expression, created_at, updated_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, '', ?9, ?10, ?11, ?12, ?12)",
                params![
                    template_id,
                    item_id,
                    name,
                    character,
                    action_name,
                    expression_name,
                    expression_symbol,
                    symbol_name,
                    template.frame_count as i64,
                    action_subtype,
                    initial_mirror as i64,
                    timestamp
                ],
            )?;
            let variant_id = transaction.last_insert_rowid();
            let output_path = self
                .sfx_dir()
                .join("variants")
                .join(variant_id.to_string())
                .join("variant.fla");
            transaction.execute(
                "UPDATE character_variants SET output_path=?1 WHERE id=?2",
                params![output_path.to_string_lossy(), variant_id],
            )?;
            transaction.execute(
                "INSERT INTO animate_tasks(kind, target_id, source_path, status, error, created_at, updated_at)
                 VALUES('variant_generate', ?1, ?2, 'queued', '', ?3, ?3)
                 ON CONFLICT(kind, target_id) DO UPDATE SET status='queued', error='',
                    updated_at=excluded.updated_at",
                params![
                    variant_id,
                    template.source_path.to_string_lossy(),
                    timestamp
                ],
            )?;
            queued += 1;
        }
        transaction.commit()?;
        Ok(queued)
    }

    /// Detects output FLA files that were adjusted and saved manually in Animate, then queues a
    /// preview-only rebuild without overwriting the user's edits.
    pub fn queue_modified_variant_previews(&self) -> Result<usize> {
        let mut conn = self.connect()?;
        let rows = {
            let mut statement = conn.prepare(
                "SELECT id, output_path, output_modified_at, output_size, preview_status
                 FROM character_variants WHERE deleted_at IS NULL ORDER BY id",
            )?;
            statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?.max(0) as u64,
                        row.get::<_, String>(4)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let transaction = conn.transaction()?;
        let timestamp = now_ms();
        let mut queued = 0usize;
        for (id, output_path, recorded_modified_at, recorded_size, preview_status) in rows {
            let path = PathBuf::from(output_path);
            if !path.is_file() {
                continue;
            }
            let metadata = fs::metadata(&path)?;
            let modified_at = metadata_modified_ms(&metadata);
            let size = metadata.len();
            if recorded_modified_at == 0 && recorded_size == 0 && preview_status == "ready" {
                // First scan after upgrading an older library: existing cache is the baseline.
                transaction.execute(
                    "UPDATE character_variants SET output_modified_at=?1, output_size=?2 WHERE id=?3",
                    params![modified_at, size as i64, id],
                )?;
                continue;
            }
            if recorded_modified_at == modified_at && recorded_size == size {
                continue;
            }
            let already_working: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM animate_tasks
                    WHERE kind='variant_preview' AND target_id=?1
                        AND status IN ('queued','rendering'))",
                [id],
                |row| row.get(0),
            )?;
            if already_working {
                continue;
            }
            transaction.execute(
                "UPDATE character_variants SET preview_status='queued', preview_error='',
                    output_modified_at=?1, output_size=?2, updated_at=?3 WHERE id=?4",
                params![modified_at, size as i64, timestamp, id],
            )?;
            transaction.execute(
                "INSERT INTO animate_tasks(kind, target_id, source_path, status, error, created_at, updated_at)
                 VALUES('variant_preview', ?1, ?2, 'queued', '', ?3, ?3)
                 ON CONFLICT(kind, target_id) DO UPDATE SET
                    source_path=excluded.source_path, status='queued', error='',
                    updated_at=excluded.updated_at",
                params![id, path.to_string_lossy(), timestamp],
            )?;
            queued += 1;
        }
        transaction.commit()?;
        Ok(queued)
    }

    pub fn list_character_variants(&self) -> Result<Vec<CharacterVariant>> {
        self.list_character_variants_internal(false)
    }

    pub fn list_trashed_character_variants(&self) -> Result<Vec<CharacterVariant>> {
        self.list_character_variants_internal(true)
    }

    fn list_character_variants_internal(&self, deleted: bool) -> Result<Vec<CharacterVariant>> {
        let conn = self.connect()?;
        load_character_variants(&conn, deleted)
    }

    fn get_character_variant_internal(&self, id: i64) -> Result<CharacterVariant> {
        let conn = self.connect()?;
        conn.query_row(
            "SELECT id, template_id, expression_item_id, name, character_name, action_name,
                    expression_name, expression_symbol, symbol_name, output_path, frame_count,
                    subtype, preview_status, preview_frame_count, preview_width, preview_height,
                    preview_fps, preview_error, created_at, updated_at, deleted_at,
                    mirror_expression, output_modified_at, output_size
             FROM character_variants WHERE id=?1",
            [id],
            map_character_variant_row,
        )
        .optional()?
        .ok_or(CoreError::EffectNotFound)
    }

    pub fn move_character_variant_to_trash(&self, id: i64) -> Result<()> {
        if self.move_character_variants_to_trash(&[id])? == 0 {
            return Err(CoreError::EffectNotFound);
        }
        Ok(())
    }

    /// Moves several finished variants to the recoverable trash in one transaction.
    /// Returns the number of rows that changed; already-trashed or missing ids are skipped.
    pub fn move_character_variants_to_trash(&self, ids: &[i64]) -> Result<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        let mut conn = self.connect()?;
        let transaction = conn.transaction()?;
        let timestamp = now_ms();
        let mut moved = 0usize;
        {
            let mut statement = transaction.prepare(
                "UPDATE character_variants SET deleted_at=?1, updated_at=?1
                 WHERE id=?2 AND deleted_at IS NULL",
            )?;
            for id in ids {
                moved += statement.execute(params![timestamp, id])?;
            }
        }
        transaction.commit()?;
        Ok(moved)
    }

    pub fn restore_character_variant(&self, id: i64) -> Result<()> {
        let conn = self.connect()?;
        let changed = conn.execute(
            "UPDATE character_variants SET deleted_at=NULL, updated_at=?1
             WHERE id=?2 AND deleted_at IS NOT NULL",
            params![now_ms(), id],
        )?;
        if changed == 0 {
            return Err(CoreError::EffectNotFound);
        }
        Ok(())
    }

    /// Permanently removes only the managed product and preview cache, never a source FLA.
    pub fn purge_character_variant(&self, id: i64) -> Result<()> {
        let variant = self.get_character_variant_internal(id)?;
        let conn = self.connect()?;
        conn.execute("DELETE FROM character_variants WHERE id=?1", [id])?;
        conn.execute(
            "DELETE FROM animate_tasks WHERE kind IN ('variant_generate','variant_preview') AND target_id=?1",
            [id],
        )?;
        let variants_root = self.sfx_dir().join("variants");
        if variant.output_path.parent().and_then(Path::parent) == Some(variants_root.as_path()) {
            if let Some(directory) = variant.output_path.parent() {
                let _ = fs::remove_dir_all(directory);
            }
        }
        let cache = self
            .sfx_dir()
            .join("cache")
            .join("variant-previews")
            .join(id.to_string());
        if cache.parent()
            == Some(
                self.sfx_dir()
                    .join("cache")
                    .join("variant-previews")
                    .as_path(),
            )
        {
            let _ = fs::remove_dir_all(cache);
        }
        Ok(())
    }

    /// Called by the CEP agent. Only one long-running task is claimed at a time.
    pub fn claim_next_animate_task(&self) -> Result<Option<AnimateTask>> {
        let conn = self.connect()?;
        let row = conn
            .query_row(
                "SELECT id, kind, target_id, source_path FROM animate_tasks
                 WHERE status='queued' ORDER BY id LIMIT 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((id, kind, target_id, source_path)) = row else {
            return Ok(None);
        };
        let work_directory = self
            .sfx_dir()
            .join("staging")
            .join("tasks")
            .join(id.to_string());
        if work_directory.exists() {
            fs::remove_dir_all(&work_directory)?;
        }
        let output_directory = work_directory.join("frames");
        fs::create_dir_all(&output_directory)?;
        let input_path = work_directory.join("input.fla");
        fs::copy(&source_path, &input_path)?;
        let timestamp = now_ms();
        let transaction = conn.unchecked_transaction()?;
        transaction.execute(
            "UPDATE animate_tasks SET status='rendering', updated_at=?1 WHERE id=?2",
            params![timestamp, id],
        )?;
        let mut task = AnimateTask {
            id,
            kind: kind.clone(),
            target_id,
            input_path,
            output_directory,
            output_path: None,
            symbol_name: String::new(),
            replacement_symbol: None,
            placeholder_symbol: None,
            result_symbol_name: None,
            expression_source: None,
            frame_count: 1,
            keyframes_json: "[]".into(),
            above_counts_json: "[]".into(),
            work_directory,
        };
        match kind.as_str() {
            "expression_preview" => {
                let (symbol, frames) = transaction.query_row(
                    "SELECT symbol_name, frame_count FROM expression_items WHERE id=?1",
                    [target_id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, i64>(1)?.max(1) as u32,
                        ))
                    },
                )?;
                transaction.execute(
                    "UPDATE expression_items SET preview_status='rendering', preview_error='' WHERE id=?1",
                    [target_id],
                )?;
                task.symbol_name = symbol;
                task.frame_count = frames;
            }
            "template_calibrate" => {
                let symbol: String = transaction.query_row(
                    "SELECT placeholder_symbol FROM character_templates WHERE id=?1",
                    [target_id],
                    |row| row.get(0),
                )?;
                task.symbol_name = symbol;
                task.frame_count = 1;
            }
            "variant_generate" => {
                let (result_symbol, replacement, pack_path, frames, expression_item) = transaction
                    .query_row(
                        "SELECT variant.symbol_name, variant.expression_symbol, pack.path,
                            variant.frame_count, variant.expression_item_id
                     FROM character_variants variant
                     JOIN expression_items item ON item.id=variant.expression_item_id
                     JOIN expression_packs pack ON pack.id=item.pack_id
                     WHERE variant.id=?1",
                        [target_id],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                                row.get::<_, i64>(3)?.max(1) as u32,
                                row.get::<_, i64>(4)?,
                            ))
                        },
                    )?;
                let (
                    action_symbol,
                    placeholder_symbol,
                    keyframes,
                    auto_orient,
                    stored_mirror,
                    template_id,
                ) = transaction.query_row(
                    "SELECT template.action_symbol, template.placeholder_symbol,
                            template.keyframes_json, template.auto_orient_expressions,
                            template.mirror_expression, variant.template_id
                     FROM character_variants variant
                     JOIN character_templates template ON template.id=variant.template_id
                     WHERE variant.id=?1",
                    [target_id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, i64>(3)? != 0,
                            row.get::<_, i64>(4)? != 0,
                            row.get::<_, i64>(5)?,
                        ))
                    },
                )?;
                let mirror_expression = if auto_orient {
                    auto_mirror_expression(&self.sfx_dir(), template_id, expression_item)
                        .unwrap_or(false)
                } else {
                    stored_mirror
                };
                let keyframes: Vec<CompositionKeyframe> =
                    serde_json::from_str(&keyframes).unwrap_or_default();
                let placements = keyframes
                    .iter()
                    .map(|frame| {
                        serde_json::json!({
                            "frameIndex": frame.frame_index,
                            "aboveCount": frame.above_count
                        })
                    })
                    .collect::<Vec<_>>();
                let output_path: String = transaction.query_row(
                    "SELECT output_path FROM character_variants WHERE id=?1",
                    [target_id],
                    |row| row.get(0),
                )?;
                if let Some(parent) = Path::new(&output_path).parent() {
                    fs::create_dir_all(parent)?;
                }
                let (expression_width, expression_height, expression_center_x, expression_center_y) =
                    transaction.query_row(
                        "SELECT preview_width, preview_height, preview_center_x, preview_center_y
                         FROM expression_items WHERE id=?1",
                        [expression_item],
                        |row| {
                            Ok((
                                row.get::<_, f64>(0)?,
                                row.get::<_, f64>(1)?,
                                row.get::<_, f64>(2)?,
                                row.get::<_, f64>(3)?,
                            ))
                        },
                    )?;
                let (
                    placeholder_width,
                    placeholder_height,
                    placeholder_center_x,
                    placeholder_center_y,
                ) = transaction.query_row(
                    "SELECT placeholder_width, placeholder_height,
                                placeholder_center_x, placeholder_center_y
                         FROM character_templates WHERE id
                            =(SELECT template_id FROM character_variants WHERE id=?1)",
                    [target_id],
                    |row| {
                        Ok((
                            row.get::<_, f64>(0)?,
                            row.get::<_, f64>(1)?,
                            row.get::<_, f64>(2)?,
                            row.get::<_, f64>(3)?,
                        ))
                    },
                )?;
                if expression_width <= 0.0
                    || expression_height <= 0.0
                    || placeholder_width <= 0.0
                    || placeholder_height <= 0.0
                {
                    return Err(CoreError::Fla("表情或占位元件的校准边界无效。".into()));
                }
                let scale = (placeholder_width / expression_width)
                    .min(placeholder_height / expression_height);
                let scale_x = if mirror_expression { -scale } else { scale };
                let translate_x = if mirror_expression {
                    placeholder_center_x + scale * expression_center_x
                } else {
                    placeholder_center_x - scale * expression_center_x
                };
                // Expression art is registered from the brow/skull downward. Aligning the lower
                // visual edge keeps eyes below a hood that overlays the upper slot while avoiding
                // any assumptions about one particular expression pack's canvas size.
                let placeholder_bottom = placeholder_center_y + placeholder_height / 2.0;
                let expression_bottom = expression_center_y + expression_height / 2.0;
                let translate_y = placeholder_bottom - scale * expression_bottom;
                let adjusted = keyframes
                    .iter()
                    .map(|frame| {
                        let m = &frame.matrix;
                        CompositionMatrix {
                            a: m.a * scale_x,
                            b: m.b * scale_x,
                            c: m.c * scale,
                            d: m.d * scale,
                            tx: m.a * translate_x + m.c * translate_y + m.tx,
                            ty: m.b * translate_x + m.d * translate_y + m.ty,
                        }
                    })
                    .collect::<Vec<_>>();
                task.symbol_name = action_symbol;
                task.replacement_symbol = Some(replacement);
                task.placeholder_symbol = Some(placeholder_symbol);
                task.result_symbol_name = Some(result_symbol);
                let expression_copy = task.work_directory.join("expression.fla");
                fs::copy(&pack_path, &expression_copy)?;
                task.expression_source = Some(expression_copy);
                task.output_path = Some(PathBuf::from(output_path));
                task.frame_count = frames;
                task.keyframes_json =
                    serde_json::to_string(&adjusted).unwrap_or_else(|_| "[]".into());
                task.above_counts_json =
                    serde_json::to_string(&placements).unwrap_or_else(|_| "[]".into());
                transaction.execute(
                    "UPDATE character_variants SET preview_status='queued', preview_error='',
                        mirror_expression=?1, updated_at=?2 WHERE id=?3",
                    params![mirror_expression as i64, timestamp, target_id],
                )?;
            }
            "variant_preview" => {
                let (symbol, output_path, frames, subtype) = transaction.query_row(
                    "SELECT symbol_name, output_path, frame_count, subtype
                     FROM character_variants WHERE id=?1",
                    [target_id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, i64>(2)?.max(1) as u32,
                            row.get::<_, String>(3)?,
                        ))
                    },
                )?;
                task.symbol_name = symbol;
                task.output_path = Some(PathBuf::from(output_path));
                task.frame_count = frames;
                task.frame_count = if subtype == "static_action" {
                    1
                } else {
                    task.frame_count
                };
            }
            _ => return Err(CoreError::Fla("未知的 Animate 代理任务。".into())),
        }
        if kind == "variant_generate" {
            transaction.execute(
                "UPDATE animate_tasks SET payload=?1 WHERE id=?2",
                params![task.keyframes_json, id],
            )?;
        }
        transaction.commit()?;
        Ok(Some(task))
    }

    /// Imports frames produced by Animate, or advances a generated product to preview export.
    pub fn complete_animate_task(&self, task_id: i64, success: bool, error: &str) -> Result<()> {
        let conn = self.connect()?;
        let (kind, target_id) = conn
            .query_row(
                "SELECT kind, target_id FROM animate_tasks WHERE id=?1",
                [task_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()?
            .ok_or(CoreError::EffectNotFound)?;
        let timestamp = now_ms();
        if !success {
            let message = if error.trim().is_empty() {
                "Animate 未完成该代理任务。"
            } else {
                error.trim()
            };
            conn.execute(
                "UPDATE animate_tasks SET status='failed', error=?1, updated_at=?2 WHERE id=?3",
                params![message, timestamp, task_id],
            )?;
            match kind.as_str() {
                "expression_preview" => {
                    conn.execute(
                        "UPDATE expression_items SET preview_status='failed', preview_error=?1 WHERE id=?2",
                        params![message, target_id],
                    )?;
                }
                "template_calibrate" => {
                    conn.execute(
                        "UPDATE character_variants SET preview_status='failed', preview_error=?1,
                            updated_at=?2
                         WHERE template_id=?3 AND deleted_at IS NULL
                            AND preview_status IN ('queued','rendering')",
                        params![message, timestamp, target_id],
                    )?;
                    conn.execute(
                        "UPDATE animate_tasks SET status='failed', error=?1, updated_at=?2
                         WHERE kind='variant_generate' AND status IN ('queued','rendering')
                            AND target_id IN
                                (SELECT id FROM character_variants WHERE template_id=?3)",
                        params![message, timestamp, target_id],
                    )?;
                }
                _ => {
                    conn.execute(
                        "UPDATE character_variants SET preview_status='failed', preview_error=?1, updated_at=?2 WHERE id=?3",
                        params![message, timestamp, target_id],
                    )?;
                }
            }
            self.clean_task_directory(task_id);
            return Ok(());
        }

        let output_directory = self
            .sfx_dir()
            .join("staging")
            .join("tasks")
            .join(task_id.to_string())
            .join("frames");
        match kind.as_str() {
            "variant_generate" => {
                let output_path: String = conn.query_row(
                    "SELECT output_path FROM character_variants WHERE id=?1",
                    [target_id],
                    |row| row.get(0),
                )?;
                if !Path::new(&output_path).is_file() {
                    return self.complete_animate_task(
                        task_id,
                        false,
                        "Animate 返回成功，但没有生成成品 FLA。",
                    );
                }
                let payload: String = conn.query_row(
                    "SELECT payload FROM animate_tasks WHERE id=?1",
                    [task_id],
                    |row| row.get(0),
                )?;
                let matrices: Vec<CompositionMatrix> =
                    serde_json::from_str(&payload).unwrap_or_default();
                let symbol_name: String = conn.query_row(
                    "SELECT symbol_name FROM character_variants WHERE id=?1",
                    [target_id],
                    |row| row.get(0),
                )?;
                if let Err(patch_error) =
                    patch_variant_matrices(Path::new(&output_path), &symbol_name, &matrices)
                {
                    return self.complete_animate_task(
                        task_id,
                        false,
                        &format!("成品已生成，但写入校准矩阵失败：{patch_error}"),
                    );
                }
                record_variant_output(&conn, target_id, Path::new(&output_path))?;
                conn.execute(
                    "UPDATE animate_tasks SET status='done', error='', updated_at=?1 WHERE id=?2",
                    params![timestamp, task_id],
                )?;
                conn.execute(
                    "INSERT INTO animate_tasks(kind, target_id, source_path, status, error, created_at, updated_at)
                     VALUES('variant_preview', ?1, ?2, 'queued', '', ?3, ?3)
                     ON CONFLICT(kind, target_id) DO UPDATE SET
                        source_path=excluded.source_path, status='queued', error='',
                        updated_at=excluded.updated_at",
                    params![target_id, output_path, timestamp],
                )?;
            }
            "expression_preview" | "variant_preview" | "template_calibrate" => {
                let fps = 24.0f32;
                match self.import_rendered_frames(&kind, target_id, &output_directory) {
                    Ok((count, width, height, center_x, center_y)) => {
                        if kind == "expression_preview" {
                            conn.execute(
                                "UPDATE expression_items SET preview_status='ready',
                                    preview_frame_count=?1, preview_width=?2, preview_height=?3,
                                    preview_fps=?4, preview_error='', preview_center_x=?5,
                                    preview_center_y=?6 WHERE id=?7",
                                params![count, width, height, fps, center_x, center_y, target_id],
                            )?;
                        } else if kind == "variant_preview" {
                            conn.execute(
                                "UPDATE character_variants SET preview_status='ready',
                                    preview_frame_count=?1, preview_width=?2, preview_height=?3,
                                    preview_fps=?4, preview_error='', updated_at=?5 WHERE id=?6",
                                params![count, width, height, fps, timestamp, target_id],
                            )?;
                            let output_path: String = conn.query_row(
                                "SELECT output_path FROM character_variants WHERE id=?1",
                                [target_id],
                                |row| row.get(0),
                            )?;
                            record_variant_output(&conn, target_id, Path::new(&output_path))?;
                        } else {
                            conn.execute(
                                "UPDATE character_templates SET placeholder_width=?1,
                                    placeholder_height=?2, placeholder_center_x=?3,
                                    placeholder_center_y=?4 WHERE id=?5",
                                params![width, height, center_x, center_y, target_id],
                            )?;
                        }
                        conn.execute(
                            "UPDATE animate_tasks SET status='done', error='', updated_at=?1 WHERE id=?2",
                            params![timestamp, task_id],
                        )?;
                    }
                    Err(import_error) => {
                        let message = import_error.to_string();
                        conn.execute(
                            "UPDATE animate_tasks SET status='failed', error=?1, updated_at=?2 WHERE id=?3",
                            params![message, timestamp, task_id],
                        )?;
                        if kind == "expression_preview" {
                            conn.execute(
                                "UPDATE expression_items SET preview_status='failed', preview_error=?1 WHERE id=?2",
                                params![message, target_id],
                            )?;
                        } else if kind == "variant_preview" {
                            conn.execute(
                                "UPDATE character_variants SET preview_status='failed', preview_error=?1, updated_at=?2 WHERE id=?3",
                                params![message, timestamp, target_id],
                            )?;
                        }
                    }
                }
            }
            _ => {}
        }
        self.clean_task_directory(task_id);
        Ok(())
    }

    fn clean_task_directory(&self, task_id: i64) {
        let directory = self
            .sfx_dir()
            .join("staging")
            .join("tasks")
            .join(task_id.to_string());
        let parent = self.sfx_dir().join("staging").join("tasks");
        if directory.parent() == Some(parent.as_path()) {
            let _ = fs::remove_dir_all(directory);
        }
    }

    fn import_rendered_frames(
        &self,
        kind: &str,
        target_id: i64,
        output_directory: &Path,
    ) -> Result<(u32, u32, u32, f32, f32)> {
        let mut sources = collect_preview_files(output_directory)
            .map_err(|_| CoreError::Fla("Animate 没有返回可用的 PNG 帧。".into()))?;
        sources.sort();
        if sources.is_empty() {
            return Err(CoreError::Fla("Animate 没有返回可用的 PNG 帧。".into()));
        }
        let mut images = Vec::with_capacity(sources.len());
        let mut union: Option<(u32, u32, u32, u32)> = None;
        for source in &sources {
            let image = image::open(source)
                .map_err(|error| CoreError::Image(format!("{}：{error}", source.display())))?
                .to_rgba8();
            let Some(bounds) = opaque_bounds(&image) else {
                continue;
            };
            union = Some(match union {
                None => bounds,
                Some(old) => (
                    old.0.min(bounds.0),
                    old.1.min(bounds.1),
                    old.2.max(bounds.2),
                    old.3.max(bounds.3),
                ),
            });
            images.push(image);
        }
        let (left, top, right, bottom) =
            union.ok_or_else(|| CoreError::Fla("Animate 导出的画面全部透明。".into()))?;
        let width = right.saturating_sub(left).max(1);
        let height = bottom.saturating_sub(top).max(1);
        let parent = match kind {
            "expression_preview" => "expression-previews",
            "variant_preview" => "variant-previews",
            _ => "template-probes",
        };
        let final_directory = self
            .sfx_dir()
            .join("cache")
            .join(parent)
            .join(target_id.to_string());
        let final_root = self.sfx_dir().join("cache").join(parent);
        if final_directory.parent() == Some(final_root.as_path()) && final_directory.exists() {
            fs::remove_dir_all(&final_directory)?;
        }
        fs::create_dir_all(&final_directory)?;
        let mut written = 0usize;
        for image in images {
            if image.width() < right || image.height() < bottom {
                continue;
            }
            let cropped = image::imageops::crop_imm(&image, left, top, width, height).to_image();
            let destination = final_directory.join(format!("frame_{:04}.png", written + 1));
            cropped
                .save_with_format(&destination, image::ImageFormat::Png)
                .map_err(|error| CoreError::Image(format!("{}：{error}", destination.display())))?;
            written += 1;
        }
        if written == 0 {
            return Err(CoreError::Fla(
                "Animate 导出的透明帧无法写入预览缓存。".into(),
            ));
        }
        Ok((
            written as u32,
            width,
            height,
            left as f32 + width as f32 / 2.0,
            top as f32 + height as f32 / 2.0,
        ))
    }

    pub fn release_materialized(&self, id: i64, content_hash: &str) -> Result<()> {
        let directory = self.cache_dir(id, content_hash)?;
        let cache_root = self.sfx_dir().join("cache").join("animate");
        // Only remove a direct child created by materialize_for_animate.
        if directory.parent() == Some(cache_root.as_path()) && directory.exists() {
            fs::remove_dir_all(directory)?;
        }
        Ok(())
    }

    /// Measures the managed library components on disk.
    pub fn storage_usage(&self) -> Result<StorageUsage> {
        let sfx = self.sfx_dir();
        let database = sfx.join("library.sqlite3");
        let mut database_bytes = file_size(&database);
        for suffix in ["-wal", "-shm"] {
            let mut path = database.clone().into_os_string();
            path.push(suffix);
            database_bytes += file_size(Path::new(&path));
        }
        Ok(StorageUsage {
            blob_bytes: directory_size(&sfx.join("blobs")),
            variant_bytes: directory_size(&sfx.join("variants")),
            cache_bytes: directory_size(&sfx.join("cache")),
            database_bytes,
        })
    }

    /// Removes regenerable thumbnail and Animate materialization caches. Preview caches that
    /// require Animate to rebuild are kept. Returns the number of bytes freed.
    pub fn clear_thumbnail_cache(&self) -> Result<u64> {
        let cache = self.sfx_dir().join("cache");
        let mut freed = 0u64;
        for name in ["thumbnails", "animate"] {
            let directory = cache.join(name);
            if directory.exists() {
                freed += directory_size(&directory);
                fs::remove_dir_all(&directory)?;
            }
        }
        Ok(freed)
    }
}

fn collect_preview_files(directory: &Path) -> Result<Vec<PathBuf>> {
    if !directory.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = fs::read_dir(directory)?
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|value| value.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
        })
        .collect::<Vec<_>>();
    files.sort();
    Ok(files)
}

fn set_meta(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO meta(key, value) VALUES(?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![key, value],
    )?;
    Ok(())
}

fn repair_expression_classifications(conn: &Connection) -> Result<()> {
    let rows = {
        let mut statement =
            conn.prepare("SELECT id, symbol_name, display_name, suggested FROM expression_items")?;
        statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)? != 0,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, symbol_name, display_name, was_suggested) in rows {
        let suggested = crate::fla::is_recognizable_expression(&symbol_name, &display_name);
        if suggested != was_suggested {
            conn.execute(
                "UPDATE expression_items SET suggested=?1 WHERE id=?2",
                params![suggested as i64, id],
            )?;
        }
    }
    Ok(())
}

fn ensure_character_sync_columns(conn: &Connection) -> Result<()> {
    for (table, column, declaration) in [
        (
            "character_templates",
            "auto_orient_expressions",
            "INTEGER NOT NULL DEFAULT 1",
        ),
        (
            "character_templates",
            "mirror_expression",
            "INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "character_variants",
            "mirror_expression",
            "INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "character_variants",
            "output_modified_at",
            "INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "character_variants",
            "output_size",
            "INTEGER NOT NULL DEFAULT 0",
        ),
    ] {
        let exists = {
            let mut statement = conn.prepare(&format!("PRAGMA table_info({table})"))?;
            statement
                .query_map([], |row| row.get::<_, String>(1))?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .iter()
                .any(|name| name == column)
        };
        if !exists {
            conn.execute(
                &format!("ALTER TABLE {table} ADD COLUMN {column} {declaration}"),
                [],
            )?;
        }
    }
    Ok(())
}

fn repair_variant_subtypes(conn: &Connection) -> Result<()> {
    conn.execute(
        "UPDATE character_variants SET subtype=(
            SELECT action.subtype FROM character_templates template
            JOIN fla_actions action ON action.project_id=template.project_id
                AND action.symbol_name=template.action_symbol
            WHERE template.id=character_variants.template_id
         )
         WHERE EXISTS(
            SELECT 1 FROM character_templates template
            JOIN fla_actions action ON action.project_id=template.project_id
                AND action.symbol_name=template.action_symbol
            WHERE template.id=character_variants.template_id
         )",
        [],
    )?;
    Ok(())
}

fn template_display_parts(name: &str, fallback_action: &str) -> (String, String) {
    if let Some((character, action)) = name.split_once('·') {
        let character = character.trim();
        let action = action.trim();
        if !character.is_empty() && !action.is_empty() {
            return (character.to_string(), action.to_string());
        }
    }
    (name.trim().to_string(), fallback_action.trim().to_string())
}

fn patch_variant_matrices(
    path: &Path,
    symbol_name: &str,
    matrices: &[CompositionMatrix],
) -> Result<()> {
    use std::io::Write;
    let entry_name = format!("LIBRARY/{symbol_name}.xml");
    let instance_name = format!("{symbol_name}__表情");
    let file = File::open(path)?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|error| CoreError::Fla(error.to_string()))?;
    let mut entries = Vec::with_capacity(archive.len());
    let mut target_xml = None;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| CoreError::Fla(error.to_string()))?;
        let name = entry.name().to_string();
        let compression = entry.compression();
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut entry, &mut bytes)?;
        if name == entry_name {
            target_xml = Some(bytes.clone());
        }
        entries.push((name, compression, bytes));
    }
    let xml_bytes =
        target_xml.ok_or_else(|| CoreError::Fla(format!("成品 FLA 缺少 {entry_name}。")))?;
    let xml = String::from_utf8(xml_bytes)
        .map_err(|error| CoreError::Fla(format!("成品动作 XML 不是 UTF-8：{error}")))?;
    let document =
        roxmltree::Document::parse(&xml).map_err(|error| CoreError::Fla(error.to_string()))?;
    let mut ranges = Vec::new();
    for instance in document.descendants().filter(|node| {
        node.tag_name().name() == "DOMSymbolInstance"
            && node.attribute("libraryItemName") == Some(instance_name.as_str())
    }) {
        if let Some(matrix) = instance
            .descendants()
            .find(|node| node.tag_name().name() == "Matrix")
        {
            ranges.push(matrix.range());
        }
    }
    if ranges.len() != matrices.len() {
        return Err(CoreError::Fla(format!(
            "成品关键帧矩阵数量不匹配：预期 {}，实际 {}。",
            matrices.len(),
            ranges.len()
        )));
    }
    let mut patched = xml;
    for (range, matrix) in ranges.iter().zip(matrices).rev() {
        let replacement = format!(
            "<Matrix a=\"{}\" b=\"{}\" c=\"{}\" d=\"{}\" tx=\"{}\" ty=\"{}\"/>",
            compact_number(matrix.a),
            compact_number(matrix.b),
            compact_number(matrix.c),
            compact_number(matrix.d),
            compact_number(matrix.tx),
            compact_number(matrix.ty)
        );
        patched.replace_range(range.clone(), &replacement);
    }
    let temporary = path.with_extension("matrix.tmp");
    if temporary.exists() {
        fs::remove_file(&temporary)?;
    }
    let output = File::create(&temporary)?;
    let mut writer = zip::ZipWriter::new(output);
    for (name, compression, bytes) in entries {
        let options = zip::write::SimpleFileOptions::default().compression_method(compression);
        writer
            .start_file(&name, options)
            .map_err(|error| CoreError::Fla(error.to_string()))?;
        let bytes = if name == entry_name {
            patched.as_bytes()
        } else {
            bytes.as_slice()
        };
        writer.write_all(bytes)?;
    }
    writer
        .finish()
        .map_err(|error| CoreError::Fla(error.to_string()))?;
    drop(archive);
    fs::remove_file(path)?;
    fs::rename(&temporary, path)?;
    Ok(())
}

fn compact_number(value: f64) -> String {
    let mut formatted = format!("{value:.12}");
    if formatted.contains('.') {
        while formatted.ends_with('0') {
            formatted.pop();
        }
        if formatted.ends_with('.') {
            formatted.pop();
        }
    }
    if formatted == "-0" {
        "0".into()
    } else {
        formatted
    }
}

fn metadata_modified_ms(metadata: &fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map(|value| value.as_millis() as i64)
        .unwrap_or(0)
}

fn record_variant_output(conn: &Connection, variant_id: i64, path: &Path) -> Result<()> {
    let metadata = fs::metadata(path)?;
    conn.execute(
        "UPDATE character_variants SET output_modified_at=?1, output_size=?2 WHERE id=?3",
        params![
            metadata_modified_ms(&metadata),
            metadata.len() as i64,
            variant_id
        ],
    )?;
    Ok(())
}

/// Scans rows as raw RGBA chunks instead of per-pixel iterators; preview canvases are often
/// 1000+ px squares, so this runs for every exported proxy frame.
fn opaque_bounds(image: &image::RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let width = image.width() as usize;
    if width == 0 || image.height() == 0 {
        return None;
    }
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;
    for (y, row) in image.as_raw().chunks_exact(width * 4).enumerate() {
        let mut row_left: Option<u32> = None;
        let mut row_right = 0u32;
        for (x, pixel) in row.chunks_exact(4).enumerate() {
            if pixel[3] > 8 {
                let x = x as u32;
                if row_left.is_none() {
                    row_left = Some(x);
                }
                row_right = x;
            }
        }
        if let Some(left) = row_left {
            found = true;
            min_x = min_x.min(left);
            max_x = max_x.max(row_right + 1);
            let y = y as u32;
            min_y = min_y.min(y);
            max_y = max_y.max(y + 1);
        }
    }
    found.then_some((min_x, min_y, max_x, max_y))
}

fn map_effect_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Effect> {
    let tags_json: String = row.get(8)?;
    let tags = serde_json::from_str(&tags_json).unwrap_or_default();
    Ok(Effect {
        id: row.get(0)?,
        name: row.get(1)?,
        fps: row.get(2)?,
        width: row.get::<_, u32>(3)?,
        height: row.get::<_, u32>(4)?,
        frame_count: row.get::<_, i64>(5)?.max(0) as usize,
        format: row.get(6)?,
        content_hash: row.get(7)?,
        tags,
        notes: row.get(9)?,
        favorite: row.get::<_, i64>(10)? != 0,
        category: AssetCategory::from_db(&row.get::<_, String>(11)?).unwrap_or_default(),
        subtype: row.get(12)?,
        group_name: row.get(13)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
        deleted_at: row.get(16)?,
        frames: Vec::new(),
    })
}

fn frames_for(conn: &Connection, effect_id: i64) -> Result<Vec<FrameInfo>> {
    let mut statement = conn.prepare(
        "SELECT position, original_name, extension, width, height, byte_size, blob_hash
         FROM effect_frames WHERE effect_id=?1 ORDER BY position",
    )?;
    let frames = statement
        .query_map([effect_id], |row| {
            Ok(FrameInfo {
                position: row.get::<_, i64>(0)?.max(0) as usize,
                original_name: row.get(1)?,
                extension: row.get(2)?,
                width: row.get(3)?,
                height: row.get(4)?,
                byte_size: row.get::<_, i64>(5)?.max(0) as u64,
                blob_hash: row.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(frames)
}

fn load_effects(conn: &Connection, deleted: bool) -> Result<Vec<Effect>> {
    let effect_sql = if deleted {
        "SELECT id, name, fps, width, height, frame_count, format, content_hash, tags, notes,
                favorite, category, subtype, group_name, created_at, updated_at, deleted_at
         FROM effects WHERE deleted_at IS NOT NULL ORDER BY deleted_at DESC, id DESC"
    } else {
        "SELECT id, name, fps, width, height, frame_count, format, content_hash, tags, notes,
                favorite, category, subtype, group_name, created_at, updated_at, deleted_at
         FROM effects WHERE deleted_at IS NULL ORDER BY updated_at DESC, id DESC"
    };
    let mut statement = conn.prepare(effect_sql)?;
    let mut effects = statement
        .query_map([], map_effect_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    let frame_sql = if deleted {
        "SELECT f.effect_id, f.position, f.original_name, f.extension, f.width, f.height,
                f.byte_size, f.blob_hash
         FROM effect_frames f JOIN effects e ON e.id=f.effect_id
         WHERE e.deleted_at IS NOT NULL ORDER BY f.effect_id, f.position"
    } else {
        "SELECT f.effect_id, f.position, f.original_name, f.extension, f.width, f.height,
                f.byte_size, f.blob_hash
         FROM effect_frames f JOIN effects e ON e.id=f.effect_id
         WHERE e.deleted_at IS NULL ORDER BY f.effect_id, f.position"
    };
    let mut statement = conn.prepare(frame_sql)?;
    let mut frames = HashMap::<i64, Vec<FrameInfo>>::new();
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            FrameInfo {
                position: row.get::<_, i64>(1)?.max(0) as usize,
                original_name: row.get(2)?,
                extension: row.get(3)?,
                width: row.get(4)?,
                height: row.get(5)?,
                byte_size: row.get::<_, i64>(6)?.max(0) as u64,
                blob_hash: row.get(7)?,
            },
        ))
    })?;
    for row in rows {
        let (effect_id, frame) = row?;
        frames.entry(effect_id).or_default().push(frame);
    }
    for effect in &mut effects {
        if let Some(list) = frames.remove(&effect.id) {
            effect.frames = list;
        }
    }
    Ok(effects)
}

fn map_fla_project_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<FlaProject> {
    Ok(FlaProject {
        id: row.get(0)?,
        path: PathBuf::from(row.get::<_, String>(1)?),
        name: row.get(2)?,
        character_name: row.get(3)?,
        file_size: row.get::<_, i64>(4)?.max(0) as u64,
        modified_at: row.get(5)?,
        indexed_at: row.get(6)?,
        deleted_at: row.get(7)?,
        actions: Vec::new(),
    })
}

fn map_fla_action_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<FlaAction> {
    Ok(FlaAction {
        id: row.get(0)?,
        project_id: row.get(1)?,
        symbol_name: row.get(2)?,
        action_name: row.get(3)?,
        subtype: row.get(4)?,
        frame_count: row.get::<_, i64>(5)?.max(0) as u32,
    })
}

fn load_fla_projects(conn: &Connection, deleted: bool) -> Result<Vec<FlaProject>> {
    let sql = if deleted {
        "SELECT id, path, name, character_name, file_size, modified_at, indexed_at, deleted_at
         FROM fla_projects WHERE deleted_at IS NOT NULL ORDER BY deleted_at DESC, id DESC"
    } else {
        "SELECT id, path, name, character_name, file_size, modified_at, indexed_at, deleted_at
         FROM fla_projects WHERE deleted_at IS NULL ORDER BY indexed_at DESC, id DESC"
    };
    let mut statement = conn.prepare(sql)?;
    let mut projects = statement
        .query_map([], map_fla_project_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    if projects.is_empty() {
        return Ok(projects);
    }
    let index = projects
        .iter()
        .enumerate()
        .map(|(position, project)| (project.id, position))
        .collect::<HashMap<_, _>>();
    let mut statement = conn.prepare(
        "SELECT id, project_id, symbol_name, action_name, subtype, frame_count
         FROM fla_actions ORDER BY project_id, ordinal, id",
    )?;
    let rows = statement.query_map([], map_fla_action_row)?;
    for row in rows {
        let action = row?;
        if let Some(&position) = index.get(&action.project_id) {
            projects[position].actions.push(action);
        }
    }
    Ok(projects)
}

fn load_backgrounds(conn: &Connection, deleted: bool) -> Result<Vec<BackgroundAsset>> {
    let sql = if deleted {
        "SELECT id, path, name, subtype, group_name, favorite, notes, created_at, updated_at, deleted_at
         FROM background_assets WHERE deleted_at IS NOT NULL ORDER BY deleted_at DESC, id DESC"
    } else {
        "SELECT id, path, name, subtype, group_name, favorite, notes, created_at, updated_at, deleted_at
         FROM background_assets WHERE deleted_at IS NULL ORDER BY group_name, name, id"
    };
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map([], |row| {
        Ok(BackgroundAsset {
            id: row.get(0)?,
            path: PathBuf::from(row.get::<_, String>(1)?),
            name: row.get(2)?,
            subtype: row.get(3)?,
            group_name: row.get(4)?,
            favorite: row.get::<_, i64>(5)? != 0,
            notes: row.get(6)?,
            created_at: row.get(7)?,
            updated_at: row.get(8)?,
            deleted_at: row.get(9)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn map_expression_item_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ExpressionItem> {
    Ok(ExpressionItem {
        id: row.get(0)?,
        pack_id: row.get(1)?,
        symbol_name: row.get(2)?,
        display_name: row.get(3)?,
        subtype: row.get(4)?,
        frame_count: row.get::<_, i64>(5)?.max(0) as u32,
        suggested: row.get::<_, i64>(6)? != 0,
        preview_status: row.get(7)?,
        preview_frame_count: row.get::<_, i64>(8)?.max(0) as u32,
        preview_width: row.get::<_, i64>(9)?.max(0) as u32,
        preview_height: row.get::<_, i64>(10)?.max(0) as u32,
        preview_fps: row.get(11)?,
        preview_error: row.get(12)?,
    })
}

fn get_expression_pack_on(conn: &Connection, id: i64) -> Result<ExpressionPack> {
    let mut pack = conn
        .query_row(
            "SELECT id, path, name, file_size, modified_at, indexed_at, deleted_at
             FROM expression_packs WHERE id=?1",
            [id],
            |row| {
                Ok(ExpressionPack {
                    id: row.get(0)?,
                    path: PathBuf::from(row.get::<_, String>(1)?),
                    name: row.get(2)?,
                    file_size: row.get::<_, i64>(3)?.max(0) as u64,
                    modified_at: row.get(4)?,
                    indexed_at: row.get(5)?,
                    deleted_at: row.get(6)?,
                    items: Vec::new(),
                })
            },
        )
        .optional()?
        .ok_or(CoreError::EffectNotFound)?;
    let mut statement = conn.prepare(
        "SELECT id, pack_id, symbol_name, display_name, subtype, frame_count, suggested,
                preview_status, preview_frame_count, preview_width, preview_height,
                preview_fps, preview_error
         FROM expression_items WHERE pack_id=?1 ORDER BY ordinal, id",
    )?;
    pack.items = statement
        .query_map([id], map_expression_item_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(pack)
}

fn load_expression_packs(conn: &Connection, deleted: bool) -> Result<Vec<ExpressionPack>> {
    let sql = if deleted {
        "SELECT id, path, name, file_size, modified_at, indexed_at, deleted_at
         FROM expression_packs WHERE deleted_at IS NOT NULL ORDER BY deleted_at DESC, id DESC"
    } else {
        "SELECT id, path, name, file_size, modified_at, indexed_at, deleted_at
         FROM expression_packs WHERE deleted_at IS NULL ORDER BY indexed_at DESC, id DESC"
    };
    let mut statement = conn.prepare(sql)?;
    let mut packs = statement
        .query_map([], |row| {
            Ok(ExpressionPack {
                id: row.get(0)?,
                path: PathBuf::from(row.get::<_, String>(1)?),
                name: row.get(2)?,
                file_size: row.get::<_, i64>(3)?.max(0) as u64,
                modified_at: row.get(4)?,
                indexed_at: row.get(5)?,
                deleted_at: row.get(6)?,
                items: Vec::new(),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    if packs.is_empty() {
        return Ok(packs);
    }
    let index = packs
        .iter()
        .enumerate()
        .map(|(position, pack)| (pack.id, position))
        .collect::<HashMap<_, _>>();
    let mut statement = conn.prepare(
        "SELECT id, pack_id, symbol_name, display_name, subtype, frame_count, suggested,
                preview_status, preview_frame_count, preview_width, preview_height,
                preview_fps, preview_error
         FROM expression_items ORDER BY pack_id, ordinal, id",
    )?;
    let rows = statement.query_map([], map_expression_item_row)?;
    for row in rows {
        let item = row?;
        if let Some(&position) = index.get(&item.pack_id) {
            packs[position].items.push(item);
        }
    }
    Ok(packs)
}

fn map_character_template_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CharacterTemplate> {
    let keyframes_json: String = row.get(7)?;
    Ok(CharacterTemplate {
        id: row.get(0)?,
        project_id: row.get(1)?,
        name: row.get(2)?,
        source_path: PathBuf::from(row.get::<_, String>(3)?),
        action_symbol: row.get(4)?,
        placeholder_symbol: row.get(5)?,
        frame_count: row.get::<_, i64>(6)?.max(0) as u32,
        keyframes: serde_json::from_str(&keyframes_json).unwrap_or_default(),
        created_at: row.get(8)?,
        placeholder_width: row.get::<_, f64>(9)? as f32,
        placeholder_height: row.get::<_, f64>(10)? as f32,
        placeholder_center_x: row.get::<_, f64>(11)? as f32,
        placeholder_center_y: row.get::<_, f64>(12)? as f32,
        auto_orient_expressions: row.get::<_, i64>(13)? != 0,
        mirror_expression: row.get::<_, i64>(14)? != 0,
    })
}

fn load_character_templates(conn: &Connection) -> Result<Vec<CharacterTemplate>> {
    let mut statement = conn.prepare(
        "SELECT template.id, template.project_id, template.name, template.source_path,
                template.action_symbol, template.placeholder_symbol, template.frame_count,
                template.keyframes_json, template.created_at, template.placeholder_width,
                template.placeholder_height, template.placeholder_center_x,
                template.placeholder_center_y, template.auto_orient_expressions,
                template.mirror_expression
         FROM character_templates template
         JOIN fla_projects project ON project.id=template.project_id
         WHERE project.deleted_at IS NULL ORDER BY template.id DESC",
    )?;
    let templates = statement
        .query_map([], map_character_template_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(templates)
}

fn map_character_variant_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CharacterVariant> {
    Ok(CharacterVariant {
        id: row.get(0)?,
        template_id: row.get(1)?,
        expression_item_id: row.get(2)?,
        name: row.get(3)?,
        character_name: row.get(4)?,
        action_name: row.get(5)?,
        expression_name: row.get(6)?,
        expression_symbol: row.get(7)?,
        symbol_name: row.get(8)?,
        output_path: PathBuf::from(row.get::<_, String>(9)?),
        frame_count: row.get::<_, i64>(10)?.max(0) as u32,
        subtype: row.get(11)?,
        preview_status: row.get(12)?,
        preview_frame_count: row.get::<_, i64>(13)?.max(0) as u32,
        preview_width: row.get::<_, i64>(14)?.max(0) as u32,
        preview_height: row.get::<_, i64>(15)?.max(0) as u32,
        preview_fps: row.get(16)?,
        preview_error: row.get(17)?,
        mirror_expression: row.get::<_, i64>(21)? != 0,
        output_modified_at: row.get(22)?,
        output_size: row.get::<_, i64>(23)?.max(0) as u64,
        created_at: row.get(18)?,
        updated_at: row.get(19)?,
        deleted_at: row.get(20)?,
    })
}

fn load_character_variants(conn: &Connection, deleted: bool) -> Result<Vec<CharacterVariant>> {
    let sql = if deleted {
        "SELECT id, template_id, expression_item_id, name, character_name, action_name,
                expression_name, expression_symbol, symbol_name, output_path, frame_count,
                subtype, preview_status, preview_frame_count, preview_width, preview_height,
                preview_fps, preview_error, created_at, updated_at, deleted_at,
                mirror_expression, output_modified_at, output_size
         FROM character_variants WHERE deleted_at IS NOT NULL
         ORDER BY deleted_at DESC, id DESC"
    } else {
        "SELECT id, template_id, expression_item_id, name, character_name, action_name,
                expression_name, expression_symbol, symbol_name, output_path, frame_count,
                subtype, preview_status, preview_frame_count, preview_width, preview_height,
                preview_fps, preview_error, created_at, updated_at, deleted_at,
                mirror_expression, output_modified_at, output_size
         FROM character_variants WHERE deleted_at IS NULL
         ORDER BY updated_at DESC, id DESC"
    };
    let mut statement = conn.prepare(sql)?;
    let variants = statement
        .query_map([], map_character_variant_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(variants)
}

fn file_size(path: &Path) -> u64 {
    fs::metadata(path)
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

fn directory_size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            total += directory_size(&entry.path());
        } else if kind.is_file() {
            total += entry.metadata().map(|metadata| metadata.len()).unwrap_or(0);
        }
    }
    total
}

fn hash_file(path: &Path) -> Result<(String, u64)> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0u8; 128 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        total += read as u64;
    }
    Ok((hex::encode(hasher.finalize()), total))
}

/// Compares the first transparent preview frame with the master's rendered placeholder.
/// Only a clear directional win is accepted; ambiguous artwork stays forward for manual choice.
fn auto_mirror_expression(sfx_dir: &Path, template_id: i64, item_id: i64) -> Option<bool> {
    let reference = collect_preview_files(
        &sfx_dir
            .join("cache")
            .join("template-probes")
            .join(template_id.to_string()),
    )
    .ok()?
    .into_iter()
    .next()?;
    let candidate = collect_preview_files(
        &sfx_dir
            .join("cache")
            .join("expression-previews")
            .join(item_id.to_string()),
    )
    .ok()?
    .into_iter()
    .next()?;
    let reference = preview_direction_signature(&reference).ok()?;
    let candidate = preview_direction_signature(&candidate).ok()?;
    let count = reference.len() as f32;
    let original = candidate
        .iter()
        .zip(&reference)
        .map(|(left, right)| left * right)
        .sum::<f32>()
        / count;
    let flipped = candidate
        .chunks_exact(64)
        .flat_map(|row| row.iter().rev())
        .zip(&reference)
        .map(|(left, right)| left * right)
        .sum::<f32>()
        / count;
    let gain = flipped - original;
    if gain >= 0.04 && (original < 0.12 || gain >= 0.15) {
        Some(true)
    } else if original - flipped >= 0.04 {
        Some(false)
    } else {
        None
    }
}

fn preview_direction_signature(path: &Path) -> Result<Vec<f32>> {
    const SIZE: u32 = 64;
    let image = image::open(path)
        .map_err(|error| CoreError::Image(format!("{}：{error}", path.display())))?
        .to_rgba8();
    let resized =
        image::imageops::resize(&image, SIZE, SIZE, image::imageops::FilterType::Triangle);
    let mut values = resized
        .pixels()
        .map(|pixel| {
            let alpha = pixel[3] as f32 / 255.0;
            let luminance =
                (0.2126 * pixel[0] as f32 + 0.7152 * pixel[1] as f32 + 0.0722 * pixel[2] as f32)
                    / 255.0;
            (1.0 - luminance) * alpha
        })
        .collect::<Vec<_>>();
    let mean = values.iter().sum::<f32>() / values.len() as f32;
    let variance = values
        .iter()
        .map(|value| {
            let difference = value - mean;
            difference * difference
        })
        .sum::<f32>()
        / values.len() as f32;
    let deviation = variance.sqrt();
    if deviation < 0.01 {
        return Ok(vec![0.0; values.len()]);
    }
    for value in &mut values {
        *value = (*value - mean) / deviation;
    }
    Ok(values)
}

fn validate_hash(hash: &str) -> Result<()> {
    if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(CoreError::UnsafePath(PathBuf::from(hash)));
    }
    Ok(())
}

fn validate_fps(fps: f32) -> Result<()> {
    if !fps.is_finite() || !(1.0..=240.0).contains(&fps) {
        return Err(CoreError::InvalidImport(
            "帧率必须在 1 到 240 之间。".into(),
        ));
    }
    Ok(())
}

fn normalize_classification(
    category: AssetCategory,
    subtype: &str,
    group_name: &str,
) -> (Option<String>, String) {
    let group_name = group_name.trim().to_string();
    match category {
        AssetCategory::Effect => (None, String::new()),
        AssetCategory::Character => {
            let subtype = if subtype == "dynamic_action" {
                "dynamic_action"
            } else {
                "static_action"
            };
            (Some(subtype.to_string()), group_name)
        }
        AssetCategory::Background => {
            if subtype == "season" {
                let season = if matches!(group_name.as_str(), "春" | "夏" | "秋" | "冬") {
                    group_name
                } else {
                    String::new()
                };
                (Some("season".to_string()), season)
            } else {
                (Some("scene".to_string()), group_name)
            }
        }
    }
}

fn clean_background_name(stem: &str) -> String {
    let mut value = stem.trim();
    if value.len() > 32 && value.is_char_boundary(value.len() - 32) {
        let split = value.len() - 32;
        let suffix = &value.as_bytes()[split..];
        let suffix_is_hash = suffix.iter().all(|byte| byte.is_ascii_hexdigit());
        let boundary_is_separator = split == 0 || !value.as_bytes()[split - 1].is_ascii_hexdigit();
        if suffix_is_hash && boundary_is_separator {
            value = value[..split].trim_end_matches(['-', '_', ' ', '·']);
        }
    }
    if value.is_empty() {
        "未命名背景".to_string()
    } else {
        value.to_string()
    }
}

fn absolute(path: &Path) -> Result<PathBuf> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(std::env::current_dir()?.join(path))
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub fn safe_file_stem(name: &str) -> String {
    let mut result = String::new();
    for ch in name.trim().chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            result.push('_');
        } else if ch.is_whitespace() {
            result.push('_');
        } else {
            result.push(ch);
        }
    }
    let trimmed = result.trim_matches(['.', ' ']).trim();
    if trimmed.is_empty() {
        "effect".into()
    } else {
        // Keep materialized names comfortably below legacy path limits.
        trimmed.chars().take(80).collect()
    }
}

trait CandidateFormat {
    fn format(&self) -> &str;
}

impl CandidateFormat for crate::grouping::CandidateFrame {
    fn format(&self) -> &str {
        &self.extension
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EffectPatch, export_effect};
    use image::{ImageFormat, Rgba, RgbaImage};

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "sequencefx-test-{label}-{}-{}",
                std::process::id(),
                STAGING_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_frame(path: &Path, color: [u8; 4]) {
        let image = RgbaImage::from_pixel(4, 3, Rgba(color));
        image.save_with_format(path, ImageFormat::Png).unwrap();
    }

    fn imported_group(directory: &Path) -> crate::ImportGroup {
        crate::group_files(&[
            directory.join("fire_0002.png"),
            directory.join("fire_0001.png"),
        ])
        .remove(0)
    }

    #[test]
    fn imports_deduplicates_exports_restores_and_purges() {
        let temp = TestDirectory::new("library");
        let source = temp.0.join("source");
        fs::create_dir_all(&source).unwrap();
        write_frame(&source.join("fire_0001.png"), [255, 120, 20, 255]);
        write_frame(&source.join("fire_0002.png"), [255, 180, 40, 180]);
        let group = imported_group(&source);
        assert_eq!(group.frames[0].original_name, "fire_0001.png");
        assert!(group.issues.is_empty());
        let library = Library::open(temp.0.join("library")).unwrap();
        let first = library
            .import_effect(ImportRequest {
                group,
                name: "火苗".into(),
                fps: 24.0,
                tags: vec!["火焰".into()],
                notes: "测试".into(),
                confirm_gaps: false,
            })
            .unwrap();
        assert_eq!(first.frame_count, 2);
        assert_eq!(first.width, 4);
        assert_eq!(first.tags, vec!["火焰"]);
        assert_eq!(first.category, AssetCategory::Effect);
        fs::remove_dir_all(&source).unwrap();

        // Copying the managed library preserves every frame reference.
        let moved = temp.0.join("moved-library");
        fs::rename(library.root(), &moved).unwrap();
        let moved_library = Library::open(&moved).unwrap();
        let paths = moved_library.frame_paths(first.id).unwrap();
        assert_eq!(paths.len(), 2);
        assert!(paths.iter().all(|path| path.is_file()));
        // Deduplicated blobs have no extension; preview decoding must inspect their signature.
        let preview = crate::decode_preview(&paths[0], 64).unwrap();
        assert_eq!((preview.width(), preview.height()), (4, 3));
        let thumbnail = moved_library.thumbnail_data_url(first.id, 64).unwrap();
        assert!(thumbnail.starts_with("data:image/png;base64,"));
        let materialized = moved_library.materialize_for_animate(first.id).unwrap();
        let expected_prefix = format!("sfx_{}_", &first.content_hash[..12]);
        assert!(materialized.frames.iter().all(|frame| {
            frame
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&expected_prefix)
        }));
        assert!(materialized.frames.iter().all(|frame| frame.is_file()));

        // A second effect reuses the same immutable blob files.
        let second_source = temp.0.join("second");
        fs::create_dir_all(&second_source).unwrap();
        write_frame(&second_source.join("fire_0001.png"), [255, 120, 20, 255]);
        write_frame(&second_source.join("fire_0002.png"), [255, 180, 40, 180]);
        let second_group = imported_group(&second_source);
        let second = moved_library
            .import_effect(ImportRequest {
                group: second_group,
                name: "火苗副本".into(),
                fps: 30.0,
                tags: vec![],
                notes: String::new(),
                confirm_gaps: false,
            })
            .unwrap();
        assert_eq!(first.content_hash, second.content_hash);

        moved_library
            .update_effect(
                first.id,
                EffectPatch {
                    name: Some("青色火苗".into()),
                    fps: Some(30.0),
                    category: Some(AssetCategory::Background),
                    subtype: Some("season".into()),
                    group_name: Some("秋".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let classified = moved_library.get_effect(first.id).unwrap();
        assert_eq!(classified.name, "青色火苗");
        assert_eq!(classified.category, AssetCategory::Background);
        assert_eq!(classified.subtype.as_deref(), Some("season"));
        assert_eq!(classified.group_name, "秋");

        let export_parent = temp.0.join("export");
        let exported = export_effect(&moved_library, first.id, &export_parent).unwrap();
        assert_eq!(exported.frame_count, 2);
        let manifest = fs::read_to_string(exported.directory.join("sequencefx.json")).unwrap();
        assert!(manifest.contains("\"frame_count\": 2"));
        let exported_frame = exported.directory.join("青色火苗_0001.png");
        let blob = moved_library.blob_path(&first.frames[0].blob_hash).unwrap();
        assert_eq!(fs::read(exported_frame).unwrap(), fs::read(blob).unwrap());

        moved_library.move_to_trash(first.id).unwrap();
        assert_eq!(moved_library.list_active().unwrap().len(), 1);
        assert_eq!(moved_library.list_trash().unwrap().len(), 1);
        moved_library.restore_from_trash(first.id).unwrap();
        assert_eq!(moved_library.list_active().unwrap().len(), 2);

        moved_library.purge_effect(first.id).unwrap();
        // The second effect still references both hashes, so its frames remain readable.
        assert_eq!(moved_library.frame_paths(second.id).unwrap().len(), 2);
        moved_library.purge_effect(second.id).unwrap();
        assert!(
            moved_library
                .blob_path(&first.frames[0].blob_hash)
                .map(|path| !path.exists())
                .unwrap()
        );
    }

    #[test]
    fn snapshot_matches_individual_lists_and_batch_purge_cleans_blobs() {
        let temp = TestDirectory::new("snapshot");
        let first_source = temp.0.join("first");
        let second_source = temp.0.join("second");
        fs::create_dir_all(&first_source).unwrap();
        fs::create_dir_all(&second_source).unwrap();
        write_frame(&first_source.join("fire_0001.png"), [10, 20, 30, 255]);
        write_frame(&first_source.join("fire_0002.png"), [40, 50, 60, 255]);
        write_frame(&second_source.join("ice_0001.png"), [1, 2, 3, 255]);
        let library = Library::open(temp.0.join("library")).unwrap();
        let first = library
            .import_effect(ImportRequest {
                group: imported_group(&first_source),
                name: "一".into(),
                fps: 24.0,
                tags: vec!["标签".into()],
                notes: String::new(),
                confirm_gaps: false,
            })
            .unwrap();
        let second = library
            .import_effect(ImportRequest {
                group: crate::group_files(&[second_source.join("ice_0001.png")]).remove(0),
                name: "二".into(),
                fps: 24.0,
                tags: vec![],
                notes: String::new(),
                confirm_gaps: false,
            })
            .unwrap();
        library.move_to_trash(second.id).unwrap();

        let snapshot = library.snapshot().unwrap();
        assert_eq!(snapshot.effects, library.list_active().unwrap());
        assert_eq!(snapshot.trash, library.list_trash().unwrap());
        assert_eq!(snapshot.effects[0].frames.len(), 2);
        assert_eq!(snapshot.trash[0].id, second.id);

        // Reopening through the current-schema fast path keeps the same catalog.
        let reopened = Library::open(library.root()).unwrap();
        assert_eq!(reopened.snapshot().unwrap().effects, snapshot.effects);

        let first_blob = library.blob_path(&first.frames[0].blob_hash).unwrap();
        let second_blob = library.blob_path(&second.frames[0].blob_hash).unwrap();
        assert_eq!(library.purge_effects(&[first.id, second.id]).unwrap(), 2);
        assert!(!first_blob.exists());
        assert!(!second_blob.exists());
        assert!(library.snapshot().unwrap().effects.is_empty());
        assert!(library.snapshot().unwrap().trash.is_empty());
        assert_eq!(library.purge_effects(&[first.id]).unwrap(), 0);
    }

    #[test]
    fn reports_storage_usage_and_clears_rebuildable_thumbnail_cache() {
        let temp = TestDirectory::new("storage");
        let source = temp.0.join("source");
        fs::create_dir_all(&source).unwrap();
        write_frame(&source.join("fire_0001.png"), [9, 8, 7, 255]);
        write_frame(&source.join("fire_0002.png"), [6, 5, 4, 255]);
        let library = Library::open(temp.0.join("library")).unwrap();
        let effect = library
            .import_effect(ImportRequest {
                group: imported_group(&source),
                name: "火苗".into(),
                fps: 24.0,
                tags: vec![],
                notes: String::new(),
                confirm_gaps: false,
            })
            .unwrap();
        let thumbnail = library.thumbnail_data_url(effect.id, 64).unwrap();
        assert!(thumbnail.starts_with("data:image/png;base64,"));
        let usage = library.storage_usage().unwrap();
        assert!(usage.blob_bytes > 0);
        assert!(usage.cache_bytes > 0);
        assert!(usage.database_bytes > 0);
        assert_eq!(
            usage.total_bytes(),
            usage.blob_bytes + usage.variant_bytes + usage.cache_bytes + usage.database_bytes
        );

        let freed = library.clear_thumbnail_cache().unwrap();
        assert!(freed > 0);
        let after = library.storage_usage().unwrap();
        assert_eq!(after.cache_bytes, 0);
        assert_eq!(after.blob_bytes, usage.blob_bytes);
        // Thumbnails can be regenerated after clearing the cache.
        assert!(
            library
                .thumbnail_data_url(effect.id, 64)
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
    }

    #[test]
    fn gap_requires_confirmation_and_does_not_invent_frames() {
        let temp = TestDirectory::new("gaps");
        let source = temp.0.join("source");
        fs::create_dir_all(&source).unwrap();
        write_frame(&source.join("smoke_0001.png"), [1, 2, 3, 255]);
        write_frame(&source.join("smoke_0003.png"), [4, 5, 6, 255]);
        let library = Library::open(temp.0.join("library")).unwrap();
        let group =
            crate::group_files(&[source.join("smoke_0003.png"), source.join("smoke_0001.png")])
                .remove(0);
        let request = ImportRequest {
            group,
            name: "烟".into(),
            fps: 24.0,
            tags: vec![],
            notes: String::new(),
            confirm_gaps: false,
        };
        assert!(library.import_effect(request.clone()).is_err());
        let imported = library
            .import_effect(ImportRequest {
                confirm_gaps: true,
                ..request
            })
            .unwrap();
        assert_eq!(imported.frame_count, 2);
        assert_eq!(imported.frames[1].original_name, "smoke_0003.png");
    }

    #[test]
    fn migrates_version_one_libraries_without_reclassifying_existing_effects() {
        let temp = TestDirectory::new("migration");
        let root = temp.0.join("library");
        fs::create_dir_all(root.join(".sfx")).unwrap();
        let conn = Connection::open(root.join(".sfx").join("library.sqlite3")).unwrap();
        conn.execute_batch(
            "
            CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            INSERT INTO meta VALUES('schema_version', '1');
            CREATE TABLE effects (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                fps REAL NOT NULL,
                width INTEGER NOT NULL,
                height INTEGER NOT NULL,
                frame_count INTEGER NOT NULL,
                format TEXT NOT NULL,
                content_hash TEXT NOT NULL,
                tags TEXT NOT NULL DEFAULT '[]',
                notes TEXT NOT NULL DEFAULT '',
                favorite INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                deleted_at INTEGER
            );
            INSERT INTO effects(name, fps, width, height, frame_count, format, content_hash,
                                tags, notes, favorite, created_at, updated_at)
            VALUES('旧特效', 24, 4, 3, 1, 'png', 'hash', '[]', '', 0, 1, 1);
            ",
        )
        .unwrap();
        drop(conn);

        let library = Library::open(&root).unwrap();
        let effects = library.list_active().unwrap();
        assert_eq!(effects.len(), 1);
        assert_eq!(effects[0].category, AssetCategory::Effect);
        assert_eq!(effects[0].subtype, None);

        let conn = Connection::open(root.join(".sfx").join("library.sqlite3")).unwrap();
        let version: String = conn
            .query_row(
                "SELECT value FROM meta WHERE key='schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, "6");
    }

    #[test]
    fn indexes_backgrounds_by_reference_and_trash_never_touches_source_files() {
        let temp = TestDirectory::new("backgrounds");
        let source = temp.0.join("背景图").join("秋季森林");
        fs::create_dir_all(&source).unwrap();
        let first = source.join("树林.jpg");
        let second = source.join("小路.png");
        image::RgbImage::from_pixel(8, 6, image::Rgb([10, 20, 30]))
            .save_with_format(&first, ImageFormat::Jpeg)
            .unwrap();
        write_frame(&second, [40, 50, 60, 255]);
        let library = Library::open(temp.0.join("library")).unwrap();
        assert_eq!(
            library
                .add_background_sources(&[temp.0.join("背景图")])
                .unwrap(),
            2
        );
        let assets = library.list_backgrounds().unwrap();
        assert_eq!(assets.len(), 2);
        assert_eq!(assets[0].group_name, "秋季森林");

        library
            .update_background(
                assets[0].id,
                BackgroundPatch {
                    subtype: Some("season".into()),
                    group_name: Some("秋".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let updated = library
            .list_backgrounds()
            .unwrap()
            .into_iter()
            .find(|asset| asset.id == assets[0].id)
            .unwrap();
        assert_eq!(updated.subtype, "season");
        assert_eq!(updated.group_name, "秋");

        library.move_background_to_trash(updated.id).unwrap();
        assert_eq!(library.list_backgrounds().unwrap().len(), 1);
        assert_eq!(library.list_trashed_backgrounds().unwrap().len(), 1);
        library.restore_background(updated.id).unwrap();
        library.move_background_to_trash(updated.id).unwrap();
        library.purge_background(updated.id).unwrap();
        assert!(first.is_file() && second.is_file());
    }

    #[test]
    fn indexes_supplied_fla_into_recoverable_project_records() {
        let Ok(sample) = std::env::var("SEQUENCEFX_FLA_SAMPLE") else {
            return;
        };
        let temp = TestDirectory::new("fla");
        let library = Library::open(temp.0.join("library")).unwrap();
        let project = library.index_fla_project(Path::new(&sample)).unwrap();
        assert_eq!(project.character_name, "黑袍");
        assert_eq!(project.actions.len(), 3);
        assert_eq!(project.actions[0].action_name, "基础动作");
        assert_eq!(project.actions[1].action_name, "蹲下");
        assert_eq!(project.actions[2].action_name, "打坐");
        library.move_fla_project_to_trash(project.id).unwrap();
        assert!(library.list_fla_projects().unwrap().is_empty());
        assert_eq!(library.list_trashed_fla_projects().unwrap().len(), 1);
        library.restore_fla_project(project.id).unwrap();
        assert_eq!(library.list_fla_projects().unwrap().len(), 1);
        assert!(Path::new(&sample).is_file());
    }

    #[test]
    fn indexes_supplied_expression_pack_into_recoverable_records() {
        let Ok(sample) = std::env::var("SEQUENCEFX_EXPRESSION_SAMPLE") else {
            return;
        };
        let temp = TestDirectory::new("expressions");
        let library = Library::open(temp.0.join("library")).unwrap();
        let pack = library.index_expression_pack(Path::new(&sample)).unwrap();
        assert_eq!(pack.items.len(), 20);
        assert_eq!(pack.items.iter().filter(|item| item.suggested).count(), 19);
        // Existing libraries are repaired on open so old generic entries cannot re-enter queues.
        {
            let conn =
                Connection::open(library.root().join(".sfx").join("library.sqlite3")).unwrap();
            conn.execute(
                "UPDATE expression_items SET suggested=1 WHERE display_name='表情'",
                [],
            )
            .unwrap();
        }
        let library = Library::open(library.root()).unwrap();
        let repaired = library.list_expression_packs().unwrap().remove(0);
        assert!(
            repaired
                .items
                .iter()
                .any(|item| item.display_name == "表情" && !item.suggested)
        );
        library.move_expression_pack_to_trash(pack.id).unwrap();
        assert!(library.list_expression_packs().unwrap().is_empty());
        assert_eq!(library.list_trashed_expression_packs().unwrap().len(), 1);
        library.restore_expression_pack(pack.id).unwrap();
        assert_eq!(library.list_expression_packs().unwrap().len(), 1);
        assert!(Path::new(&sample).is_file());
    }

    #[test]
    fn imports_agent_rendered_preview_frames_with_uniform_transparent_crop() {
        let Ok(sample) = std::env::var("SEQUENCEFX_EXPRESSION_SAMPLE") else {
            return;
        };
        let temp = TestDirectory::new("preview-agent");
        let library = Library::open(temp.0.join("library")).unwrap();
        let pack = library.index_expression_pack(Path::new(&sample)).unwrap();
        assert_eq!(library.queue_expression_previews(pack.id).unwrap(), 19);
        let task = library.claim_next_animate_task().unwrap().unwrap();
        assert_eq!(task.kind, "expression_preview");
        fs::create_dir_all(&task.output_directory).unwrap();
        let mut first = RgbaImage::from_pixel(40, 30, Rgba([0, 0, 0, 0]));
        for y in 6..14 {
            for x in 8..20 {
                first.put_pixel(x, y, Rgba([240, 80, 40, 255]));
            }
        }
        first
            .save_with_format(
                task.output_directory.join("frame-0001.png"),
                ImageFormat::Png,
            )
            .unwrap();
        let mut second = RgbaImage::from_pixel(40, 30, Rgba([0, 0, 0, 0]));
        for y in 8..17 {
            for x in 10..24 {
                second.put_pixel(x, y, Rgba([40, 180, 240, 255]));
            }
        }
        second
            .save_with_format(
                task.output_directory.join("frame-0002.png"),
                ImageFormat::Png,
            )
            .unwrap();
        library.complete_animate_task(task.id, true, "").unwrap();
        let refreshed = library.list_expression_packs().unwrap().remove(0);
        let item = refreshed
            .items
            .iter()
            .find(|item| item.id == task.target_id)
            .unwrap();
        assert_eq!(item.preview_status, "ready");
        assert_eq!(item.preview_frame_count, 2);
        assert_eq!((item.preview_width, item.preview_height), (16, 11));
        assert_eq!(library.expression_preview_paths(item.id).unwrap().len(), 2);
        assert!(!task.work_directory.exists());
    }

    #[test]
    fn reads_saved_master_matrices_depths_and_frames() {
        let sample = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.measure/untitled-dynamic-inspect.fla");
        if !sample.is_file() {
            return;
        }
        let parsed = crate::parse_composition_template(&sample, "未来原始人", "表情110").unwrap();
        assert_eq!(parsed.frame_count, 6);
        assert_eq!(parsed.keyframes.len(), 2);
        assert_eq!(parsed.keyframes[0].above_count, 3);
        assert_eq!(parsed.keyframes[1].frame_index, 3);
        assert!((parsed.keyframes[1].tx - 90.8).abs() < 0.001);
        assert!((parsed.keyframes[1].ty - 95.0).abs() < 0.001);
    }

    #[test]
    fn rewrites_calibrated_matrices_inside_an_animate_saved_fla() {
        let probe = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.measure/compose-probe/variant-calibrated6.fla");
        if !probe.is_file() {
            return;
        }
        let temp = TestDirectory::new("matrix-patch");
        let output = temp.0.join("variant.fla");
        fs::copy(&probe, &output).unwrap();
        let matrices = vec![
            CompositionMatrix {
                a: 0.514,
                b: 0.0,
                c: 0.0,
                d: 0.514,
                tx: 85.213,
                ty: 148.07,
            },
            CompositionMatrix {
                a: 0.514,
                b: 0.0,
                c: 0.0,
                d: 0.514,
                tx: 91.513,
                ty: 152.82,
            },
        ];
        patch_variant_matrices(&output, "ProbeVariantCalibrated", &matrices).unwrap();
        let file = File::open(&output).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut xml = String::new();
        archive
            .by_name("LIBRARY/ProbeVariantCalibrated.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        assert!(xml.contains("a=\"0.514\""));
        assert!(xml.contains("tx=\"85.213\""));
        assert!(xml.contains("ty=\"152.82\""));
        assert!(xml.contains("ProbeVariantCalibrated__表情"));
    }

    #[test]
    fn calibrates_master_slot_from_real_expression_and_placeholder_bounds() {
        let Ok(expression_sample) = std::env::var("SEQUENCEFX_EXPRESSION_SAMPLE") else {
            return;
        };
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let master = workspace.join(".measure/untitled-dynamic-inspect.fla");
        let placeholder_frame = workspace.join(".measure/render-probe-2/frame00.png");
        if !master.is_file() || !placeholder_frame.is_file() {
            return;
        }
        let temp = TestDirectory::new("calibration");
        let library = Library::open(temp.0.join("library")).unwrap();
        let project = library.index_fla_project(&master).unwrap();
        let template = library
            .create_character_template(project.id, "未来原始人")
            .unwrap();
        assert_eq!(template.placeholder_symbol, "表情110");
        let pack = library
            .index_expression_pack(Path::new(&expression_sample))
            .unwrap();
        {
            let conn = library.connect().unwrap();
            conn.execute(
                "UPDATE expression_items SET preview_status='ready', preview_frame_count=3,
                    preview_width=154, preview_height=97, preview_center_x=77,
                    preview_center_y=48.5 WHERE pack_id=?1 AND suggested=1",
                [pack.id],
            )
            .unwrap();
        }
        assert_eq!(
            library
                .queue_character_variants(template.id, pack.id)
                .unwrap(),
            19
        );
        let calibration = library.claim_next_animate_task().unwrap().unwrap();
        assert_eq!(calibration.kind, "template_calibrate");
        fs::copy(
            &placeholder_frame,
            calibration.output_directory.join("frame-0001.png"),
        )
        .unwrap();
        library
            .complete_animate_task(calibration.id, true, "")
            .unwrap();
        let template = library.list_character_templates().unwrap().remove(0);
        assert_eq!(
            (template.placeholder_width, template.placeholder_height),
            (111.0, 150.0)
        );
        let compose = library.claim_next_animate_task().unwrap().unwrap();
        assert_eq!(compose.kind, "variant_generate");
        let matrices: Vec<CompositionMatrix> =
            serde_json::from_str(&compose.keyframes_json).unwrap();
        assert_eq!(matrices.len(), 2);
        assert!((matrices[0].a - 0.5141).abs() < 0.001);
        assert!((matrices[0].tx - 85.213).abs() < 0.02);
        assert!((matrices[0].ty - 148.08).abs() < 0.05);
        assert!((matrices[1].tx - matrices[0].tx - 6.3).abs() < 0.02);
        assert!((matrices[1].ty - matrices[0].ty - 4.75).abs() < 0.02);
    }

    #[test]
    fn regenerating_reuses_the_variant_record_instead_of_creating_duplicates() {
        let temp = TestDirectory::new("regenerate-variant");
        let library = Library::open(temp.0.join("library")).unwrap();
        let pack_path = temp.0.join("pack.fla");
        let role_path = temp.0.join("role.fla");
        fs::write(&pack_path, b"pack").unwrap();
        fs::write(&role_path, b"role").unwrap();
        {
            let conn = library.connect().unwrap();
            conn.execute(
                "INSERT INTO expression_packs(path,name,file_size,modified_at,indexed_at)
                 VALUES(?1,'表情包',1,1,1)",
                [pack_path.to_string_lossy()],
            )
            .unwrap();
            let pack_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO expression_items(pack_id,symbol_name,display_name,subtype,
                    frame_count,suggested,preview_status,preview_frame_count,preview_width,
                    preview_height,preview_fps,preview_error,preview_center_x,preview_center_y,ordinal)
                 VALUES(?1,'开心','开心','dynamic_action',6,1,'ready',6,100,80,24,'',50,40,0)",
                [pack_id],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO fla_projects(path,name,character_name,file_size,modified_at,indexed_at)
                 VALUES(?1,'角色','角色',1,1,1)",
                [role_path.to_string_lossy()],
            )
            .unwrap();
            let project_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO fla_actions(project_id,symbol_name,action_name,subtype,frame_count,ordinal)
                 VALUES(?1,'角色','角色动作','static_action',1,0)",
                [project_id],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO character_templates(project_id,name,source_path,action_symbol,
                    placeholder_symbol,frame_count,keyframes_json,placeholder_width,
                    placeholder_height,placeholder_center_x,placeholder_center_y,created_at)
                 VALUES(?1,'角色 · 角色动作',?2,'角色','占位',1,
                    '[{\"frame_index\":0,\"above_count\":0,\"matrix\":{\"a\":1,\"b\":0,\"c\":0,\"d\":1,\"tx\":0,\"ty\":0}}]',
                    100,80,50,40,1)",
                params![project_id, role_path.to_string_lossy()],
            )
            .unwrap();
        }
        let pack_id: i64 = library
            .connect()
            .unwrap()
            .query_row("SELECT id FROM expression_packs", [], |row| row.get(0))
            .unwrap();
        let template_id: i64 = library
            .connect()
            .unwrap()
            .query_row("SELECT id FROM character_templates", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            library
                .queue_character_variants(template_id, pack_id)
                .unwrap(),
            1
        );
        let original = library.list_character_variants().unwrap().remove(0);
        assert_eq!(original.subtype, "static_action");
        assert_eq!(
            library
                .rename_character_template(template_id, "新角色 · 新动作")
                .unwrap(),
            1
        );
        let renamed = library.list_character_variants().unwrap().remove(0);
        assert_eq!(renamed.name, "新角色_新动作_开心");
        assert_eq!(renamed.character_name, "新角色");
        assert_eq!(renamed.action_name, "新动作");
        {
            let conn = library.connect().unwrap();
            conn.execute(
                "UPDATE animate_tasks SET status='done' WHERE kind='variant_generate'",
                [],
            )
            .unwrap();
        }
        library
            .move_character_variant_to_trash(original.id)
            .unwrap();
        assert_eq!(
            library
                .queue_character_variants(template_id, pack_id)
                .unwrap(),
            1
        );
        let active = library.list_character_variants().unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].id, original.id);
        assert_eq!(active[0].name, "新角色_新动作_开心");
        assert_eq!(active[0].preview_status, "queued");
        assert!(
            library
                .list_trashed_character_variants()
                .unwrap()
                .is_empty()
        );
        let task_status: String = library
            .connect()
            .unwrap()
            .query_row(
                "SELECT status FROM animate_tasks WHERE kind='variant_generate' AND target_id=?1",
                [original.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(task_status, "queued");
        library
            .set_character_template_mirror(template_id, true)
            .unwrap();
        let mirrored = library.claim_next_animate_task().unwrap().unwrap();
        let matrices: Vec<CompositionMatrix> =
            serde_json::from_str(&mirrored.keyframes_json).unwrap();
        assert!((matrices[0].a + 1.0).abs() < 0.001);
        assert!((matrices[0].tx - 100.0).abs() < 0.001);
        assert_eq!(
            library.list_character_variants().unwrap()[0].mirror_expression,
            true
        );
        let edited_output = active[0].output_path.clone();
        fs::create_dir_all(edited_output.parent().unwrap()).unwrap();
        fs::write(&edited_output, b"manual-animate-edit").unwrap();
        library
            .connect()
            .unwrap()
            .execute(
                "UPDATE character_variants SET preview_status='ready',
                    output_modified_at=1, output_size=1 WHERE id=?1",
                [original.id],
            )
            .unwrap();
        assert_eq!(library.queue_modified_variant_previews().unwrap(), 1);
        assert_eq!(
            library.list_character_variants().unwrap()[0].preview_status,
            "queued"
        );
        library
            .connect()
            .unwrap()
            .execute(
                "UPDATE character_variants SET preview_status='ready' WHERE id=?1",
                [original.id],
            )
            .unwrap();
        // Re-clicking Generate must skip completed products and preserve manual FLA edits.
        assert_eq!(
            library
                .queue_character_variants(template_id, pack_id)
                .unwrap(),
            0
        );
        assert_eq!(fs::read(&edited_output).unwrap(), b"manual-animate-edit");
    }

    #[test]
    fn auto_orientation_tests_the_horizontal_flip_before_accepting_it() {
        let temp = TestDirectory::new("orientation");
        let sfx = temp.0.join(".sfx");
        let reference_dir = sfx.join("cache/template-probes/7");
        let candidate_dir = sfx.join("cache/expression-previews/8");
        fs::create_dir_all(&reference_dir).unwrap();
        fs::create_dir_all(&candidate_dir).unwrap();

        let mut reference = RgbaImage::from_pixel(64, 64, Rgba([0, 0, 0, 0]));
        for y in 8..56 {
            for x in 5..23 {
                reference.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
            for x in 49..55 {
                reference.put_pixel(x, y, Rgba([15, 15, 15, 255]));
            }
        }
        let reference_path = reference_dir.join("frame_0001.png");
        reference
            .save_with_format(&reference_path, ImageFormat::Png)
            .unwrap();

        let candidate_path = candidate_dir.join("frame_0001.png");
        reference
            .save_with_format(&candidate_path, ImageFormat::Png)
            .unwrap();
        assert_eq!(auto_mirror_expression(&sfx, 7, 8), Some(false));

        image::imageops::flip_horizontal(&reference)
            .save_with_format(&candidate_path, ImageFormat::Png)
            .unwrap();
        assert_eq!(auto_mirror_expression(&sfx, 7, 8), Some(true));
    }
}
