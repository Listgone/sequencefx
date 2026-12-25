use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, ComboBox, Context, DragValue, FontId, Frame, Id, Layout, Margin,
    RichText, ScrollArea, Sense, Stroke, TextEdit, TextureHandle, TextureOptions, Vec2,
};
use sequencefx_core::{
    AssetCategory, BackgroundAsset, BackgroundPatch, CharacterTemplate, CharacterVariant, Effect,
    EffectPatch, ExpressionPack, FlaProject, GroupIssue, ImportGroup, ImportRequest, Library,
    StorageUsage, export_effect, frame_sort_key, group_files, scan_inputs,
};

use crate::animate::{self, LaunchOutcome};
use crate::media::{
    PreviewDecoder, PreviewSession, StageBackground, ThumbnailLoader, ThumbnailResult,
};
use crate::pipe::{last_activity_ms, start_bridge};
use crate::theme::{
    FontKind, Palette, SPACE_2XL, SPACE_L, SPACE_M, SPACE_S, SPACE_XL, SPACE_XS, Settings,
    ThemeKind, apply_theme, install_fonts, paint_ambient_background,
};
use crate::ui::{
    CharacterTone, GlassKind, character_tone, glass_frame, paint_character_surface,
    paint_elliptical_disc, paint_glass_card, paint_glass_panel, paint_quad_fill,
    paint_quad_outline, paint_quad_texture, paint_soft_ellipse_glow, paint_soft_glow,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum MainView {
    Library,
    Expressions,
    Detail,
    Trash,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharacterSection {
    Products,
    Templates,
    Sources,
}

struct Toast {
    message: String,
    error: bool,
    created: Instant,
    expires: Instant,
}

struct DetailForm {
    name: String,
    fps: f32,
    tags: String,
    notes: String,
    category: AssetCategory,
    subtype: String,
    group_name: String,
}

struct BackgroundForm {
    name: String,
    subtype: String,
    group_name: String,
    notes: String,
}

struct PendingBackgroundImport {
    inputs: Vec<PathBuf>,
    file_count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum TrashItemKind {
    Effect,
    FlaProject,
    CharacterVariant,
    Background,
    ExpressionPack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct TrashItem {
    kind: TrashItemKind,
    id: i64,
}

impl BackgroundForm {
    fn from_asset(asset: &BackgroundAsset) -> Self {
        Self {
            name: asset.name.clone(),
            subtype: asset.subtype.clone(),
            group_name: asset.group_name.clone(),
            notes: asset.notes.clone(),
        }
    }
}

impl DetailForm {
    fn from_effect(effect: &Effect) -> Self {
        Self {
            name: effect.name.clone(),
            fps: effect.fps,
            tags: effect.tags.join("，"),
            notes: effect.notes.clone(),
            category: effect.category,
            subtype: effect
                .subtype
                .clone()
                .unwrap_or_else(|| default_subtype(effect.category).to_string()),
            group_name: effect.group_name.clone(),
        }
    }
}

enum AsyncEvent {
    ScanDone(Result<Vec<ImportGroup>, String>),
    ImportDone(Result<usize, String>),
    ExportDone(Result<PathBuf, String>),
    AnimateLaunched(Result<LaunchOutcome, String>),
}

struct ReviewGroup {
    group: ImportGroup,
    included: bool,
    merge_checked: bool,
    name: String,
    fps: f32,
    tags: String,
    confirm_gaps: bool,
    selected_frames: BTreeSet<PathBuf>,
    expanded: bool,
}

impl ReviewGroup {
    fn new(group: ImportGroup) -> Self {
        let name = clean_group_name(&group);
        let expanded = !group.issues.is_empty() || group.frames.len() <= 8;
        Self {
            group,
            included: true,
            merge_checked: false,
            name,
            fps: 24.0,
            tags: String::new(),
            confirm_gaps: false,
            selected_frames: BTreeSet::new(),
            expanded,
        }
    }

    fn refresh(&mut self) {
        self.group.refresh();
        self.selected_frames
            .retain(|path| self.group.frames.iter().any(|frame| &frame.path == path));
        if !self.group.has_missing_frames() {
            self.confirm_gaps = false;
        }
    }

    fn is_ready(&self) -> bool {
        !self.group.frames.is_empty()
            && !self.group.has_blocking_issue()
            && (!self.group.has_missing_frames() || self.confirm_gaps)
    }
}

struct ReviewState {
    groups: Vec<ReviewGroup>,
}

pub struct SequenceFxApp {
    library: Option<Library>,
    effects: Vec<Effect>,
    trash: Vec<Effect>,
    fla_projects: Vec<FlaProject>,
    trashed_fla_projects: Vec<FlaProject>,
    expression_packs: Vec<ExpressionPack>,
    trashed_expression_packs: Vec<ExpressionPack>,
    expanded_expression_packs: HashSet<i64>,
    character_templates: Vec<CharacterTemplate>,
    character_variants: Vec<CharacterVariant>,
    trashed_character_variants: Vec<CharacterVariant>,
    expression_preview_paths: std::collections::HashMap<i64, Vec<PathBuf>>,
    variant_preview_paths: std::collections::HashMap<i64, Vec<PathBuf>>,
    last_disk_refresh: Instant,
    last_output_scan: Instant,
    variant_pack_choices: std::collections::HashMap<i64, i64>,
    editing_character_template: Option<(i64, String)>,
    backgrounds: Vec<BackgroundAsset>,
    trashed_backgrounds: Vec<BackgroundAsset>,
    root_shared: Arc<RwLock<Option<PathBuf>>>,
    settings: Settings,
    palette: Palette,
    view: MainView,
    active_tag: Option<String>,
    favorites_only: bool,
    category_filter: Option<AssetCategory>,
    character_section: CharacterSection,
    character_filter: Option<String>,
    selected_character: Option<String>,
    expanded_character: Option<String>,
    reveal_character_actions: bool,
    character_gallery_position: f32,
    character_gallery_dragging: bool,
    variant_selection: HashSet<i64>,
    variant_select_anchor: Option<i64>,
    variant_selection_mode: bool,
    background_filter: Option<String>,
    season_filter: Option<String>,
    search: String,
    detail_effect: Option<Effect>,
    detail_form: Option<DetailForm>,
    editing_background: Option<(i64, BackgroundForm)>,
    pending_background_import: Option<PendingBackgroundImport>,
    review: Option<ReviewState>,
    scanning: bool,
    importing: bool,
    exporting: bool,
    events_tx: Sender<AsyncEvent>,
    events_rx: Receiver<AsyncEvent>,
    preview_decoder: PreviewDecoder,
    preview: Option<PreviewSession>,
    thumbnail_loader: ThumbnailLoader,
    thumbnails: std::collections::HashMap<i64, TextureHandle>,
    thumbnail_requested: HashSet<i64>,
    toast: Option<Toast>,
    trash_selection: HashSet<TrashItem>,
    confirm_purge: Option<Vec<TrashItem>>,
    last_frame_time: Instant,
    settings_usage: Option<StorageUsage>,
    settings_usage_failed: bool,
    animate_launching: bool,
    animate_path_checked: bool,
    detected_animate_path: Option<PathBuf>,
}

impl SequenceFxApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_fonts(&cc.egui_ctx);
        let mut settings = Settings::load();
        let palette = apply_theme(&cc.egui_ctx, settings.theme);
        let (events_tx, events_rx) = mpsc::channel();
        let root_shared = Arc::new(RwLock::new(None));
        start_bridge(Arc::clone(&root_shared));
        let mut app = Self {
            library: None,
            effects: Vec::new(),
            trash: Vec::new(),
            fla_projects: Vec::new(),
            trashed_fla_projects: Vec::new(),
            expression_packs: Vec::new(),
            trashed_expression_packs: Vec::new(),
            expanded_expression_packs: HashSet::new(),
            character_templates: Vec::new(),
            character_variants: Vec::new(),
            trashed_character_variants: Vec::new(),
            expression_preview_paths: std::collections::HashMap::new(),
            variant_preview_paths: std::collections::HashMap::new(),
            last_disk_refresh: Instant::now(),
            last_output_scan: Instant::now(),
            variant_pack_choices: std::collections::HashMap::new(),
            editing_character_template: None,
            backgrounds: Vec::new(),
            trashed_backgrounds: Vec::new(),
            root_shared,
            palette,
            settings: settings.clone(),
            view: MainView::Library,
            active_tag: None,
            favorites_only: false,
            category_filter: Some(AssetCategory::Effect),
            character_section: CharacterSection::Products,
            character_filter: None,
            selected_character: None,
            expanded_character: None,
            reveal_character_actions: false,
            character_gallery_position: 0.0,
            character_gallery_dragging: false,
            variant_selection: HashSet::new(),
            variant_select_anchor: None,
            variant_selection_mode: false,
            background_filter: None,
            season_filter: None,
            search: String::new(),
            detail_effect: None,
            detail_form: None,
            editing_background: None,
            pending_background_import: None,
            review: None,
            scanning: false,
            importing: false,
            exporting: false,
            events_tx,
            events_rx,
            preview_decoder: PreviewDecoder::new(),
            preview: None,
            thumbnail_loader: ThumbnailLoader::new(),
            thumbnails: std::collections::HashMap::new(),
            thumbnail_requested: HashSet::new(),
            toast: None,
            trash_selection: HashSet::new(),
            confirm_purge: None,
            last_frame_time: Instant::now(),
            settings_usage: None,
            settings_usage_failed: false,
            animate_launching: false,
            animate_path_checked: false,
            detected_animate_path: None,
        };
        let initial = settings.library.take().or_else(default_library_path);
        if let Some(path) = initial {
            if let Err(error) = app.open_library(path, false) {
                app.notify(error, true);
            }
        }
        app
    }

    fn open_library(&mut self, path: PathBuf, notify: bool) -> Result<(), String> {
        let library = Library::open(&path).map_err(|error| error.to_string())?;
        let _ = library.queue_modified_variant_previews();
        let _ = library.reconcile_auto_oriented_variants();
        let snapshot = library.snapshot().map_err(|error| error.to_string())?;
        *self
            .root_shared
            .write()
            .map_err(|_| "无法更新联动状态。".to_string())? = Some(library.root().to_path_buf());
        self.settings.library = Some(library.root().to_path_buf());
        self.settings.save();
        self.library = Some(library);
        self.effects = snapshot.effects;
        self.trash = snapshot.trash;
        self.fla_projects = snapshot.fla_projects;
        self.trashed_fla_projects = snapshot.trashed_fla_projects;
        self.expression_packs = snapshot.expression_packs;
        self.trashed_expression_packs = snapshot.trashed_expression_packs;
        self.character_templates = snapshot.character_templates;
        self.character_variants = snapshot.character_variants;
        self.trashed_character_variants = snapshot.trashed_character_variants;
        self.expression_preview_paths.clear();
        self.variant_preview_paths.clear();
        self.backgrounds = snapshot.backgrounds;
        self.trashed_backgrounds = snapshot.trashed_backgrounds;
        self.view = MainView::Library;
        self.category_filter = Some(AssetCategory::Effect);
        self.character_filter = None;
        self.selected_character = None;
        self.expanded_character = None;
        self.reveal_character_actions = false;
        self.character_gallery_position = 0.0;
        self.character_gallery_dragging = false;
        self.variant_selection.clear();
        self.variant_select_anchor = None;
        self.variant_selection_mode = false;
        self.background_filter = None;
        self.season_filter = None;
        self.favorites_only = false;
        self.active_tag = None;
        self.search.clear();
        self.detail_effect = None;
        self.detail_form = None;
        self.editing_background = None;
        self.pending_background_import = None;
        self.preview = None;
        self.settings_usage = None;
        self.settings_usage_failed = false;
        self.thumbnails.clear();
        self.thumbnail_requested.clear();
        if notify {
            self.notify("已打开素材库。", false);
        }
        Ok(())
    }

    fn choose_library(&mut self) {
        if let Some(path) = rfd::FileDialog::new().pick_folder() {
            if let Err(error) = self.open_library(path, true) {
                self.notify(error, true);
            }
        }
    }

    fn refresh(&mut self) {
        let Some(library) = self.library.clone() else {
            return;
        };
        let result = library.snapshot().map_err(|error| error.to_string());
        match result {
            Ok(snapshot) => {
                let previous_expressions = self
                    .expression_packs
                    .iter()
                    .flat_map(|pack| pack.items.iter())
                    .map(|item| (item.id, item.preview_status.clone()))
                    .collect::<std::collections::HashMap<_, _>>();
                let previous_variants = self
                    .character_variants
                    .iter()
                    .map(|variant| {
                        (
                            variant.id,
                            (
                                variant.preview_status.clone(),
                                variant.output_modified_at,
                                variant.output_size,
                            ),
                        )
                    })
                    .collect::<std::collections::HashMap<_, _>>();
                self.effects = snapshot.effects;
                self.trash = snapshot.trash;
                self.fla_projects = snapshot.fla_projects;
                self.trashed_fla_projects = snapshot.trashed_fla_projects;
                self.backgrounds = snapshot.backgrounds;
                self.trashed_backgrounds = snapshot.trashed_backgrounds;
                self.expression_packs = snapshot.expression_packs;
                self.trashed_expression_packs = snapshot.trashed_expression_packs;
                self.character_templates = snapshot.character_templates;
                self.character_variants = snapshot.character_variants;
                self.trashed_character_variants = snapshot.trashed_character_variants;
                let expression_completed = self
                    .expression_packs
                    .iter()
                    .flat_map(|pack| pack.items.iter())
                    .filter(|item| {
                        previous_expressions.get(&item.id).is_some_and(|old| {
                            matches!(old.as_str(), "queued" | "rendering")
                                && item.preview_status == "ready"
                        })
                    })
                    .count();
                let expression_failed = self
                    .expression_packs
                    .iter()
                    .flat_map(|pack| pack.items.iter())
                    .filter(|item| {
                        previous_expressions.get(&item.id).is_some_and(|old| {
                            matches!(old.as_str(), "queued" | "rendering")
                                && item.preview_status == "failed"
                        })
                    })
                    .count();
                let variant_completed = self
                    .character_variants
                    .iter()
                    .filter(|variant| {
                        previous_variants.get(&variant.id).is_some_and(|old| {
                            matches!(old.0.as_str(), "queued" | "rendering")
                                && variant.preview_status == "ready"
                        })
                    })
                    .count();
                let variant_failed = self
                    .character_variants
                    .iter()
                    .filter(|variant| {
                        previous_variants.get(&variant.id).is_some_and(|old| {
                            matches!(old.0.as_str(), "queued" | "rendering")
                                && variant.preview_status == "failed"
                        })
                    })
                    .count();
                let changed_variants = self
                    .character_variants
                    .iter()
                    .filter(|variant| {
                        previous_variants.get(&variant.id).is_none_or(|old| {
                            old.0 != variant.preview_status
                                || old.1 != variant.output_modified_at
                                || old.2 != variant.output_size
                        })
                    })
                    .map(|variant| variant.id)
                    .collect::<Vec<_>>();
                for variant_id in changed_variants {
                    self.variant_preview_paths.remove(&variant_id);
                    let base = variant_texture_key(variant_id, 0);
                    self.thumbnails
                        .retain(|key, _| !(*key >= base && *key < base.saturating_add(1_000)));
                    self.thumbnail_requested
                        .retain(|key| !(*key >= base && *key < base.saturating_add(1_000)));
                }
                let mut valid_ids = self
                    .effects
                    .iter()
                    .chain(self.trash.iter())
                    .map(|effect| effect.id)
                    .collect::<HashSet<_>>();
                valid_ids.extend(
                    self.backgrounds
                        .iter()
                        .chain(self.trashed_backgrounds.iter())
                        .map(|asset| -asset.id),
                );
                valid_ids.extend(
                    self.expression_packs
                        .iter()
                        .flat_map(|pack| pack.items.iter())
                        .filter(|item| item.preview_status == "ready")
                        .flat_map(|item| {
                            (0..item.preview_frame_count.max(1) as usize)
                                .map(move |frame| expression_texture_key(item.id, frame))
                        }),
                );
                valid_ids.extend(
                    self.character_variants
                        .iter()
                        .filter(|variant| variant.preview_status == "ready")
                        .flat_map(|variant| {
                            (0..variant.preview_frame_count.max(1) as usize)
                                .map(move |frame| variant_texture_key(variant.id, frame))
                        }),
                );
                let expression_ids = self
                    .expression_packs
                    .iter()
                    .flat_map(|pack| pack.items.iter())
                    .filter(|item| item.preview_status == "ready")
                    .map(|item| item.id)
                    .collect::<HashSet<_>>();
                self.expression_preview_paths
                    .retain(|id, _| expression_ids.contains(id));
                let variant_ids = self
                    .character_variants
                    .iter()
                    .filter(|variant| variant.preview_status == "ready")
                    .map(|variant| variant.id)
                    .collect::<HashSet<_>>();
                self.variant_preview_paths
                    .retain(|id, _| variant_ids.contains(id));
                let all_variant_ids = self
                    .character_variants
                    .iter()
                    .chain(self.trashed_character_variants.iter())
                    .map(|variant| variant.id)
                    .collect::<HashSet<_>>();
                self.variant_selection
                    .retain(|id| all_variant_ids.contains(id));
                if self
                    .variant_select_anchor
                    .is_some_and(|id| !all_variant_ids.contains(&id))
                {
                    self.variant_select_anchor = None;
                }
                self.thumbnails.retain(|id, _| valid_ids.contains(id));
                self.thumbnail_requested.retain(|id| valid_ids.contains(id));
                if let Some(detail) = &self.detail_effect {
                    self.detail_effect = self
                        .effects
                        .iter()
                        .find(|effect| effect.id == detail.id)
                        .cloned();
                    if self.detail_effect.is_none() {
                        self.view = MainView::Library;
                        self.preview = None;
                    }
                }
                let mut completed = Vec::new();
                if expression_completed > 0 {
                    completed.push(format!("{expression_completed} 个表情预览"));
                }
                if variant_completed > 0 {
                    completed.push(format!("{variant_completed} 个成品角色"));
                }
                let mut failed = Vec::new();
                if expression_failed > 0 {
                    failed.push(format!("{expression_failed} 个表情预览"));
                }
                if variant_failed > 0 {
                    failed.push(format!("{variant_failed} 个成品角色"));
                }
                if !completed.is_empty() || !failed.is_empty() {
                    let mut message = String::new();
                    if !completed.is_empty() {
                        message.push_str(&format!("已完成 {}。", completed.join("、")));
                    }
                    if !failed.is_empty() {
                        if !message.is_empty() {
                            message.push(' ');
                        }
                        message.push_str(&format!(
                            "失败 {}；再次点击“生成”或“预览”只处理失败、缺失或新增项。",
                            failed.join("、")
                        ));
                    }
                    self.notify(message, !failed.is_empty());
                }
            }
            Err(error) => self.notify(error, true),
        }
    }

    fn notify(&mut self, message: impl Into<String>, error: bool) {
        let now = Instant::now();
        self.toast = Some(Toast {
            message: message.into(),
            error,
            created: now,
            expires: now + Duration::from_secs(if error { 6 } else { 3 }),
        });
    }

    fn scan_and_review(&mut self, inputs: Vec<PathBuf>) {
        if inputs.is_empty() || self.scanning || self.importing {
            return;
        }
        self.scanning = true;
        let sender = self.events_tx.clone();
        thread::spawn(move || {
            let result = scan_inputs(&inputs)
                .and_then(|files| Ok(group_files(&files)))
                .map_err(|error| error.to_string());
            let _ = sender.send(AsyncEvent::ScanDone(result));
        });
    }

    fn choose_files(&mut self) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter("静态帧图片", &["png", "jpg", "jpeg", "webp"])
            .pick_files()
        {
            self.scan_and_review(paths);
        }
    }

    fn add_fla_project_dialog(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Adobe Animate 工程", &["fla"])
            .pick_file()
        else {
            return;
        };
        let Some(library) = self.library.clone() else {
            return;
        };
        match library.index_fla_project(&path) {
            Ok(project) => {
                let action_count = project.actions.len();
                self.refresh();
                self.notify(
                    format!(
                        "已索引角色“{}”：{} 个动作",
                        project.character_name, action_count
                    ),
                    false,
                );
            }
            Err(error) => self.notify(error.to_string(), true),
        }
    }

    fn add_expression_packs_dialog(&mut self) {
        let Some(paths) = rfd::FileDialog::new()
            .add_filter("Adobe Animate 表情包", &["fla"])
            .pick_files()
        else {
            return;
        };
        let Some(library) = self.library.clone() else {
            return;
        };
        let mut packs = 0usize;
        let mut items = 0usize;
        for path in paths {
            match library.index_expression_pack(&path) {
                Ok(pack) => {
                    packs += 1;
                    items += pack.items.iter().filter(|item| item.suggested).count();
                }
                Err(error) => {
                    self.notify(
                        format!(
                            "{}：{error}",
                            path.file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or("表情包")
                        ),
                        true,
                    );
                    return;
                }
            }
        }
        self.refresh();
        self.notify(
            format!("已加入 {packs} 个表情包，发现 {items} 个推荐表情元件。"),
            false,
        );
    }

    fn add_background_files_dialog(&mut self) {
        let Some(paths) = rfd::FileDialog::new()
            .add_filter("背景图片", &["png", "jpg", "jpeg", "webp"])
            .pick_files()
        else {
            return;
        };
        self.add_background_inputs(paths);
    }

    fn add_background_folder_dialog(&mut self) {
        let Some(path) = rfd::FileDialog::new().pick_folder() else {
            return;
        };
        match scan_inputs(std::slice::from_ref(&path)) {
            Ok(files) if files.is_empty() => {
                self.notify("该文件夹里没有支持的背景图片。", true);
            }
            Ok(files) => {
                self.pending_background_import = Some(PendingBackgroundImport {
                    inputs: vec![path],
                    file_count: files.len(),
                });
            }
            Err(error) => self.notify(error.to_string(), true),
        }
    }

    fn add_background_inputs(&mut self, inputs: Vec<PathBuf>) {
        let Some(library) = self.library.clone() else {
            return;
        };
        match library.add_background_sources(&inputs) {
            Ok(count) => {
                self.refresh();
                self.notify(format!("已按原位置收录 {count} 张背景图。"), false);
            }
            Err(error) => self.notify(error.to_string(), true),
        }
    }

    fn drain_events(&mut self, _ctx: &Context) {
        while let Ok(event) = self.events_rx.try_recv() {
            match event {
                AsyncEvent::ScanDone(Ok(groups)) => {
                    self.scanning = false;
                    if groups.is_empty() {
                        self.notify("没有找到支持的 PNG、JPEG 或 WebP 图片。", true);
                    } else {
                        let default_fps = self.settings.default_import_fps;
                        self.review = Some(ReviewState {
                            groups: groups
                                .into_iter()
                                .map(|group| {
                                    let mut review = ReviewGroup::new(group);
                                    review.fps = default_fps;
                                    review
                                })
                                .collect(),
                        });
                    }
                }
                AsyncEvent::ScanDone(Err(error)) => {
                    self.scanning = false;
                    self.notify(error, true);
                }
                AsyncEvent::ImportDone(result) => {
                    self.importing = false;
                    self.review = None;
                    self.refresh();
                    match result {
                        Ok(count) => self.notify(format!("已导入 {count} 个特效。"), false),
                        Err(error) => self.notify(error, true),
                    }
                }
                AsyncEvent::ExportDone(result) => {
                    self.exporting = false;
                    match result {
                        Ok(path) => self.notify(format!("序列包已导出：{}", path.display()), false),
                        Err(error) => self.notify(error, true),
                    }
                }
                AsyncEvent::AnimateLaunched(result) => {
                    self.animate_launching = false;
                    self.animate_path_checked = false;
                    match result {
                        Ok(LaunchOutcome::AlreadyRunning) => self.notify(
                            "Adobe Animate 已在运行；若未看到 SequenceFX 面板，请在“窗口 > 扩展 > SequenceFX”中打开。",
                            false,
                        ),
                        Ok(LaunchOutcome::Launched(path)) => match animate::panel_status() {
                            animate::PanelStatus::Installed => self.notify(
                                format!(
                                    "已唤起 Adobe Animate（{}），面板连接后会自动开始处理任务。",
                                    path.display()
                                ),
                                false,
                            ),
                            animate::PanelStatus::Outdated => self.notify(
                                "已唤起 Adobe Animate，但本机 SequenceFX 面板版本较旧。请重新运行 AnimatePanel\\install-panel-dev.ps1 更新面板。",
                                true,
                            ),
                            animate::PanelStatus::Missing => self.notify(
                                "已唤起 Adobe Animate，但未检测到 SequenceFX 面板；请先运行 AnimatePanel\\install-panel-dev.ps1 安装面板。",
                                true,
                            ),
                        },
                        Err(error) => self.notify(error, true),
                    }
                }
            }
        }
    }

    fn request_animate_launch(&mut self) {
        if self.animate_launching {
            return;
        }
        self.animate_launching = true;
        let configured = self.settings.animate_path.clone();
        let sender = self.events_tx.clone();
        thread::spawn(move || {
            let result = animate::launch(configured.as_deref());
            let _ = sender.send(AsyncEvent::AnimateLaunched(result));
        });
    }

    fn submit_import(&mut self) {
        let Some(review) = self.review.as_ref() else {
            return;
        };
        if review
            .groups
            .iter()
            .filter(|group| group.included)
            .any(|group| !group.is_ready())
        {
            self.notify("仍有分组需要处理。", true);
            return;
        }
        let review = self.review.take().expect("review checked above");
        let mut requests = Vec::new();
        for group in review.groups.into_iter().filter(|group| group.included) {
            requests.push(ImportRequest {
                group: group.group,
                name: group.name,
                fps: group.fps,
                tags: split_tags(&group.tags),
                notes: String::new(),
                confirm_gaps: group.confirm_gaps,
            });
        }
        if requests.is_empty() {
            self.notify("没有选中要导入的分组。", true);
            return;
        }
        let Some(library) = self.library.clone() else {
            return;
        };
        self.importing = true;
        let sender = self.events_tx.clone();
        thread::spawn(move || {
            let mut count = 0usize;
            let result = requests.into_iter().try_fold(count, |_, request| {
                library
                    .import_effect(request)
                    .map(|_| {
                        count += 1;
                        count
                    })
                    .map_err(|error| error.to_string())
            });
            let _ = sender.send(AsyncEvent::ImportDone(match result {
                Ok(count) => Ok(count),
                Err(error) if count > 0 => Err(format!("已成功导入 {count} 个，后续失败：{error}")),
                Err(error) => Err(error),
            }));
        });
    }

    fn open_detail(&mut self, id: i64, ctx: &Context) {
        let Some(library) = &self.library else {
            return;
        };
        let Some(effect) = self.effects.iter().find(|effect| effect.id == id).cloned() else {
            return;
        };
        match library.frame_paths(id) {
            Ok(paths) => {
                let generation = self.preview_decoder.reset();
                let mut preview = PreviewSession::new(generation, paths, effect.fps);
                preview.looping = self.settings.default_loop;
                preview.playing = self.settings.auto_play_preview;
                preview.stage_background = self.settings.default_stage_background;
                self.preview = Some(preview);
                self.detail_form = Some(DetailForm::from_effect(&effect));
                self.detail_effect = Some(effect);
                self.view = MainView::Detail;
                self.request_preview_window(ctx);
            }
            Err(error) => self.notify(error.to_string(), true),
        }
    }

    fn close_detail(&mut self) {
        self.preview_decoder.reset();
        self.preview = None;
        self.detail_effect = None;
        self.detail_form = None;
        self.view = MainView::Library;
    }

    fn request_preview_window(&mut self, ctx: &Context) {
        let Some(preview) = self.preview.as_ref() else {
            return;
        };
        let length = preview.length();
        if length == 0 {
            return;
        }
        let mut wanted = Vec::new();
        for offset in 0..7 {
            let index = preview.current + offset;
            if index >= length {
                if !preview.looping {
                    break;
                }
                wanted.push(index % length);
            } else {
                wanted.push(index);
            }
        }
        let playing = preview.playing;
        for index in wanted {
            request_preview_index(self, index);
        }
        if playing {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }

    fn drain_decoders(&mut self, ctx: &Context) {
        while let Some(result) = self.preview_decoder.try_recv() {
            if let Some(preview) = &mut self.preview {
                preview.accept(ctx, result);
            }
        }
        while let Some(ThumbnailResult { effect_id, image }) = self.thumbnail_loader.try_recv() {
            let texture = ctx.load_texture(
                format!("thumbnail-{effect_id}"),
                image,
                TextureOptions::LINEAR,
            );
            self.thumbnails.insert(effect_id, texture);
        }
    }

    fn ensure_thumbnails(&mut self) {
        let Some(library) = &self.library else {
            return;
        };
        for effect in &self.effects {
            if self.thumbnails.contains_key(&effect.id)
                || self.thumbnail_requested.contains(&effect.id)
            {
                continue;
            }
            if let Some(frame) = effect.frames.first() {
                if let Ok(path) = library.blob_path(&frame.blob_hash) {
                    self.thumbnail_requested.insert(effect.id);
                    self.thumbnail_loader.request(effect.id, path);
                }
            }
        }
    }

    /// Preview frame lists are loaded on first use so opening the character page never opens
    /// one SQLite connection per catalog row.
    fn load_expression_preview_paths(&mut self, item_id: i64) {
        if self.expression_preview_paths.contains_key(&item_id) {
            return;
        }
        let Some(library) = self.library.clone() else {
            return;
        };
        if let Ok(paths) = library.expression_preview_paths(item_id) {
            self.expression_preview_paths.insert(item_id, paths);
        }
    }

    fn load_variant_preview_paths(&mut self, variant_id: i64) {
        if self.variant_preview_paths.contains_key(&variant_id) {
            return;
        }
        let Some(library) = self.library.clone() else {
            return;
        };
        if let Ok(paths) = library.variant_preview_paths(variant_id) {
            self.variant_preview_paths.insert(variant_id, paths);
        }
    }

    fn request_character_texture(&mut self, key: i64, path: PathBuf) {
        if self.thumbnails.contains_key(&key) || !self.thumbnail_requested.insert(key) {
            return;
        }
        self.thumbnail_loader.request(key, path);
    }

    fn ready_expression_thumbnail(
        &mut self,
        item: &sequencefx_core::ExpressionItem,
    ) -> Option<TextureHandle> {
        if item.preview_status != "ready" {
            return None;
        }
        self.load_expression_preview_paths(item.id);
        let paths = self.expression_preview_paths.remove(&item.id)?;
        let thumbnail = if let Some(first) = paths.first() {
            let key = expression_texture_key(item.id, 0);
            self.request_character_texture(key, first.clone());
            self.thumbnails.get(&key).cloned()
        } else {
            None
        };
        self.expression_preview_paths.insert(item.id, paths);
        thumbnail
    }

    /// Cards always show the first frame; playback only happens in the detail preview.
    fn ready_variant_thumbnail(&mut self, variant: &CharacterVariant) -> Option<TextureHandle> {
        if variant.preview_status != "ready" {
            return None;
        }
        self.load_variant_preview_paths(variant.id);
        let Some(paths) = self.variant_preview_paths.remove(&variant.id) else {
            return None;
        };
        let thumbnail = if let Some(first) = paths.first() {
            let key = variant_texture_key(variant.id, 0);
            self.request_character_texture(key, first.clone());
            self.thumbnails.get(&key).cloned()
        } else {
            None
        };
        self.variant_preview_paths.insert(variant.id, paths);
        thumbnail
    }

    fn save_detail(&mut self) {
        let (Some(effect_id), Some(form), Some(library)) = (
            self.detail_effect.as_ref().map(|effect| effect.id),
            self.detail_form.as_ref(),
            self.library.as_ref(),
        ) else {
            return;
        };
        let patch = EffectPatch {
            name: Some(form.name.clone()),
            fps: Some(form.fps),
            tags: Some(split_tags(&form.tags)),
            notes: Some(form.notes.clone()),
            favorite: None,
            category: Some(form.category),
            subtype: Some(form.subtype.clone()),
            group_name: Some(form.group_name.clone()),
        };
        match library.update_effect(effect_id, patch) {
            Ok(()) => {
                self.refresh();
                if let Some(updated) = self
                    .effects
                    .iter()
                    .find(|candidate| candidate.id == effect_id)
                    .cloned()
                {
                    if let Some(preview) = &mut self.preview {
                        preview.fps = updated.fps;
                    }
                    self.detail_effect = Some(updated);
                }
                self.notify("素材信息已保存。", false);
            }
            Err(error) => self.notify(error.to_string(), true),
        }
    }

    fn toggle_favorite(&mut self) {
        let (Some(effect), Some(library)) = (&self.detail_effect, &self.library) else {
            return;
        };
        let patch = EffectPatch {
            favorite: Some(!effect.favorite),
            ..Default::default()
        };
        match library.update_effect(effect.id, patch) {
            Ok(()) => self.refresh(),
            Err(error) => self.notify(error.to_string(), true),
        }
    }

    fn export_current(&mut self) {
        let (Some(effect), Some(library)) = (&self.detail_effect, &self.library) else {
            return;
        };
        let Some(parent) = rfd::FileDialog::new()
            .set_title("选择序列包输出目录")
            .pick_folder()
        else {
            return;
        };
        let library = library.clone();
        let id = effect.id;
        let sender = self.events_tx.clone();
        self.exporting = true;
        thread::spawn(move || {
            let result = export_effect(&library, id, &parent)
                .map(|result| result.directory)
                .map_err(|error| error.to_string());
            let _ = sender.send(AsyncEvent::ExportDone(result));
        });
    }

    fn move_current_to_trash(&mut self) {
        let (Some(effect), Some(library)) = (&self.detail_effect, &self.library) else {
            return;
        };
        match library.move_to_trash(effect.id) {
            Ok(()) => {
                self.close_detail();
                self.refresh();
                self.notify("已移到回收站，可随时恢复。", false);
            }
            Err(error) => self.notify(error.to_string(), true),
        }
    }

    fn effect_matches(&self, effect: &Effect, query: &str) -> bool {
        (!self.favorites_only || effect.favorite)
            && self
                .category_filter
                .is_none_or(|category| effect.category == category)
            && (effect.category != AssetCategory::Character
                || self
                    .character_filter
                    .as_ref()
                    .is_none_or(|subtype| effect.subtype.as_ref() == Some(subtype)))
            && (effect.category != AssetCategory::Background
                || self
                    .background_filter
                    .as_ref()
                    .is_none_or(|subtype| effect.subtype.as_ref() == Some(subtype)))
            && self.season_filter.as_ref().is_none_or(|season| {
                effect.category != AssetCategory::Background
                    || self.background_filter.as_deref() != Some("season")
                    || effect.group_name == *season
            })
            && self
                .active_tag
                .as_ref()
                .is_none_or(|tag| effect.tags.iter().any(|item| item == tag))
            && (query.is_empty()
                || effect.name.to_lowercase().contains(query)
                || effect
                    .tags
                    .iter()
                    .any(|tag| tag.to_lowercase().contains(query))
                || effect.notes.to_lowercase().contains(query)
                || effect.group_name.to_lowercase().contains(query)
                || category_label(effect.category).contains(query))
    }

    fn all_tags(&self) -> Vec<(String, usize)> {
        let mut counts = std::collections::BTreeMap::<String, usize>::new();
        for effect in &self.effects {
            for tag in &effect.tags {
                *counts.entry(tag.clone()).or_default() += 1;
            }
        }
        counts.into_iter().collect()
    }

    fn action_matches(&self, project: &FlaProject, action: &sequencefx_core::FlaAction) -> bool {
        if self
            .character_filter
            .as_ref()
            .is_some_and(|subtype| action.subtype != *subtype)
        {
            return false;
        }
        let query = self.search.trim().to_lowercase();
        query.is_empty()
            || project.character_name.to_lowercase().contains(&query)
            || project.name.to_lowercase().contains(&query)
            || action.action_name.to_lowercase().contains(&query)
            || action.symbol_name.to_lowercase().contains(&query)
    }

    fn filtered_fla_action_count(&self) -> usize {
        self.fla_projects
            .iter()
            .map(|project| {
                project
                    .actions
                    .iter()
                    .filter(|action| self.action_matches(project, action))
                    .count()
            })
            .sum()
    }

    fn character_variant_matches(&self, variant: &CharacterVariant, query: &str) -> bool {
        self.character_filter
            .as_ref()
            .is_none_or(|subtype| variant.subtype == *subtype)
            && (query.is_empty()
                || variant.name.to_lowercase().contains(query)
                || variant.character_name.to_lowercase().contains(query)
                || variant.action_name.to_lowercase().contains(query)
                || variant.expression_name.to_lowercase().contains(query))
    }

    fn filtered_character_variant_count(&self) -> usize {
        let query = self.search.trim().to_lowercase();
        self.character_variants
            .iter()
            .filter(|variant| self.character_variant_matches(variant, &query))
            .count()
    }

    fn background_matches(&self, asset: &BackgroundAsset, query: &str) -> bool {
        (!self.favorites_only || asset.favorite)
            && self
                .background_filter
                .as_ref()
                .is_none_or(|subtype| asset.subtype == *subtype)
            && self.season_filter.as_ref().is_none_or(|season| {
                self.background_filter.as_deref() != Some("season") || asset.group_name == *season
            })
            && (query.is_empty()
                || asset.name.to_lowercase().contains(query)
                || asset.group_name.to_lowercase().contains(query)
                || asset.notes.to_lowercase().contains(query))
    }

    fn filtered_background_count(&self) -> usize {
        let query = self.search.trim().to_lowercase();
        self.backgrounds
            .iter()
            .filter(|asset| self.background_matches(asset, &query))
            .count()
    }

    fn request_background_thumbnail(&mut self, asset: &BackgroundAsset) {
        let key = -asset.id;
        if self.thumbnails.contains_key(&key) || !self.thumbnail_requested.insert(key) {
            return;
        }
        if asset.path.is_file() {
            self.thumbnail_loader.request(key, asset.path.clone());
        }
    }

    fn render_character_library(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &Context,
        classified_effects: Vec<Effect>,
    ) {
        let palette = self.palette;
        let stage_background = self.settings.default_stage_background;
        let expression_mode = self.view == MainView::Expressions;
        let character_page = self.character_section;
        let has_actions = self.fla_projects.iter().any(|project| {
            project
                .actions
                .iter()
                .any(|action| self.action_matches(project, action))
        });
        if expression_mode && self.expression_packs.is_empty() {
            ui.add_space(SPACE_2XL * 2.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("还没有表情包")
                        .font(FontId::new(19.0, FontKind::Strong.family())),
                );
                ui.add_space(SPACE_S);
                ui.label(
                    RichText::new("添加表情 FLA 后，会自动识别、预览并保存在独立的表情包栏目。")
                        .color(palette.muted),
                );
                ui.add_space(SPACE_L);
                if ui
                    .add(ButtonStyle::primary("添加表情包", palette))
                    .clicked()
                {
                    self.add_expression_packs_dialog();
                }
            });
            return;
        }
        if !expression_mode
            && ((character_page == CharacterSection::Products
                && self.filtered_character_variant_count() == 0)
                || (character_page == CharacterSection::Templates
                    && self.character_templates.is_empty())
                || (character_page == CharacterSection::Sources
                    && !has_actions
                    && classified_effects.is_empty()))
        {
            let (title, description, action) = if character_page == CharacterSection::Products {
                (
                    "还没有成品角色",
                    "切换到“合成母版”选择表情包后生成成品角色。",
                    "前往合成母版",
                )
            } else if character_page == CharacterSection::Templates {
                (
                    "还没有角色合成母版",
                    "先在角色原料 FLA 中准备带占位图形的动作母版，再点击“发现合成母版”。",
                    "前往角色原料",
                )
            } else {
                (
                    "还没有角色原料",
                    "添加角色 FLA 工程后，会离线读取动作、帧数和符号来源位置。",
                    "添加 FLA 项目",
                )
            };
            ui.add_space(SPACE_2XL * 2.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(title).font(FontId::new(19.0, FontKind::Strong.family())));
                ui.add_space(SPACE_S);
                ui.label(RichText::new(description).color(palette.muted));
                ui.add_space(SPACE_L);
                if ui.add(ButtonStyle::primary(action, palette)).clicked() {
                    if character_page == CharacterSection::Products {
                        self.character_section = CharacterSection::Templates;
                    } else if character_page == CharacterSection::Templates {
                        self.character_section = CharacterSection::Sources;
                    } else {
                        self.add_fla_project_dialog();
                    }
                }
            });
            return;
        }

        // Move catalog rows out for the duration of rendering so the 30 fps animation
        // repaint can borrow them without cloning every model object each frame.
        let projects = std::mem::take(&mut self.fla_projects);
        let expression_packs = std::mem::take(&mut self.expression_packs);
        let templates = std::mem::take(&mut self.character_templates);
        let all_variants = std::mem::take(&mut self.character_variants);
        let query = self.search.trim().to_lowercase();
        let variants = all_variants
            .iter()
            .filter(|variant| self.character_variant_matches(variant, &query))
            .collect::<Vec<_>>();

        let mut open_project: Option<PathBuf> = None;
        let mut trash_project: Option<i64> = None;
        let mut open_expression_pack: Option<PathBuf> = None;
        let mut trash_expression_pack: Option<i64> = None;
        let mut toggle_expression_pack: Option<i64> = None;
        let mut queue_preview_pack: Option<i64> = None;
        let mut compose_template: Option<(i64, i64)> = None;
        let mut discover_templates: Option<i64> = None;
        let mut trash_variant: Option<i64> = None;
        let mut batch_trash_variants: Vec<i64> = Vec::new();
        let mut rename_template: Option<(i64, String)> = None;
        let mut cycle_template_orientation: Option<(i64, bool, bool)> = None;
        let expanded_for_pin = expression_packs
            .iter()
            .filter(|pack| self.expanded_expression_packs.contains(&pack.id))
            .collect::<Vec<_>>();
        if expression_mode && !expanded_for_pin.is_empty() {
            glass_frame(palette, 16, Margin::symmetric(14, 9), GlassKind::Card).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("已展开表情包")
                            .color(palette.muted)
                            .size(12.0),
                    );
                    for pack in &expanded_for_pin {
                        if ui
                            .add(ButtonStyle::secondary(
                                &format!("收起 {}", pack.name),
                                palette,
                            ))
                            .clicked()
                        {
                            toggle_expression_pack = Some(pack.id);
                        }
                    }
                });
            });
            ui.add_space(SPACE_S);
        }
        ScrollArea::vertical()
            .id_salt("character_library_scroll")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                if !expression_mode {
                if character_page == CharacterSection::Templates
                    && templates.is_empty()
                    && !expression_packs.is_empty()
                    && !projects.is_empty()
                {
                    glass_frame(palette, 20, Margin::same(18), GlassKind::Card)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("把表情套到角色上")
                                    .font(FontId::new(15.0, FontKind::Strong.family())),
                            );
                            ui.add_space(SPACE_XS);
                            ui.label(
                                RichText::new(
                                    "1. 在 Animate 中准备不含原五官的角色动作图形元件，并在脸部放一个图形作为表情占位。",
                                )
                                .color(palette.muted),
                            );
                            ui.label(
                                RichText::new(
                                    "2. 保存母版 FLA，在本页添加项目，再点该角色的“发现合成母版”。",
                                )
                                .color(palette.muted),
                            );
                            ui.label(
                                RichText::new(
                                    "3. 选择表情包并生成成品；到 Animate 面板按角色筛选、加载并拖入当前图层帧。",
                                )
                                .color(palette.muted),
                            );
                        });
                    ui.add_space(SPACE_M);
                }
                if character_page == CharacterSection::Sources {
                for project in &projects {
                    let actions = project
                        .actions
                        .iter()
                        .filter(|action| self.action_matches(project, action))
                        .collect::<Vec<_>>();
                    if actions.is_empty() {
                        continue;
                    }
                    Frame::new()
                        .fill(palette.raised)
                        .corner_radius(16)
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&project.character_name)
                                                .font(FontId::new(15.0, FontKind::Strong.family()))
                                                .color(palette.text),
                                        );
                                        ui.add_space(SPACE_XS);
                                        for action in actions.iter().take(5) {
                                            let label = format!(
                                                "{} · {} 帧",
                                                action.action_name, action.frame_count
                                            );
                                            let response = ui.add(
                                                egui::Button::new(
                                                    RichText::new(label)
                                                        .color(palette.muted)
                                                        .size(11.0),
                                                )
                                                .frame(false),
                                            );
                                            if response
                                                .on_hover_text(format!(
                                                    "符号：{}\n单击复制符号名",
                                                    action.symbol_name
                                                ))
                                                .clicked()
                                            {
                                                ctx.copy_text(action.symbol_name.clone());
                                            }
                                        }
                                        if actions.len() > 5 {
                                            ui.label(
                                                RichText::new(format!("+{}", actions.len() - 5))
                                                    .color(palette.faint)
                                                    .size(11.0),
                                            );
                                        }
                                    });
                                    ui.label(
                                        RichText::new(format!(
                                            "{} · {}",
                                            project.name,
                                            project
                                                .path
                                                .file_name()
                                                .and_then(|name| name.to_str())
                                                .unwrap_or("FLA")
                                        ))
                                        .color(palette.faint)
                                        .size(11.0),
                                    )
                                    .on_hover_text(project.path.display().to_string());
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.menu_button("更多", |ui| {
                                        if ui.button("打开 FLA").clicked() {
                                            open_project = Some(project.path.clone());
                                            ui.close_menu();
                                        }
                                        if ui.button("移到回收站").clicked() {
                                            trash_project = Some(project.id);
                                            ui.close_menu();
                                        }
                                    });
                                    if expression_packs.is_empty() {
                                        ui.add_enabled(false, ButtonStyle::secondary("发现母版", palette))
                                            .on_disabled_hover_text("先添加至少一个表情包");
                                    } else if ui
                                        .add(ButtonStyle::primary("发现母版", palette))
                                        .on_hover_text("查找动作内的表情占位并建立合成母版")
                                        .clicked()
                                    {
                                        discover_templates = Some(project.id);
                                    }
                                });
                            });
                        });
                    ui.add_space(SPACE_S);
                }
                }
                if character_page == CharacterSection::Templates && !templates.is_empty() {
                    for template in &templates {
                        Frame::new()
                            .fill(palette.raised)
                            .corner_radius(16)
                            .inner_margin(Margin::symmetric(14, 9))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(&template.name)
                                                .font(FontId::new(15.0, FontKind::Strong.family())),
                                        )
                                        .on_hover_text(format!(
                                            "{} 帧 · {} 个关键帧\n动作符号：{}\n占位：{}",
                                            template.frame_count,
                                            template.keyframes.len(),
                                            template.action_symbol,
                                            template.placeholder_symbol
                                        ));
                                        ui.label(
                                            RichText::new(format!(
                                                "{} 帧 · {} 关键帧 · 占位 {}",
                                                template.frame_count, template.keyframes.len(), template.placeholder_symbol
                                            ))
                                            .color(palette.faint)
                                            .size(11.0),
                                        );
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.menu_button("更多", |ui| {
                                            if ui.button("重命名").clicked() {
                                                rename_template =
                                                    Some((template.id, template.name.clone()));
                                                ui.close_menu();
                                            }
                                        });
                                        if !expression_packs.is_empty() {
                                            let chosen = self
                                                .variant_pack_choices
                                                .get(&template.id)
                                                .copied()
                                                .unwrap_or(expression_packs[0].id);
                                            let mut selected = chosen;
                                            let selected_name = expression_packs
                                                .iter()
                                                .find(|pack| pack.id == selected)
                                                .map(|pack| pack.name.as_str())
                                                .unwrap_or("选择表情包");
                                            ComboBox::from_id_salt(("variant-pack", template.id))
                                                .selected_text(truncate_text(selected_name, 14.0))
                                                .width(150.0)
                                                .show_ui(ui, |ui| {
                                                    for pack in &expression_packs {
                                                        ui.selectable_value(
                                                            &mut selected,
                                                            pack.id,
                                                            &pack.name,
                                                        );
                                                    }
                                                });
                                            self.variant_pack_choices
                                                .insert(template.id, selected);
                                        }
                                        let orientation_label = if template.auto_orient_expressions {
                                            "朝向 · 自动"
                                        } else if template.mirror_expression {
                                            "朝向 · 翻转"
                                        } else {
                                            "朝向 · 正向"
                                        };
                                        if ui
                                            .add(ButtonStyle::secondary(orientation_label, palette))
                                            .on_hover_text(
                                                "自动：对比占位图与表情预览，明显反向时先水平翻转\n正向：强制不翻转\n翻转：强制水平翻转\n同一角色的各动作建议保持同一朝向；切换后会重建该母版的现有成品",
                                            )
                                            .clicked()
                                        {
                                            let next = if template.auto_orient_expressions {
                                                (false, false)
                                            } else if template.mirror_expression {
                                                (true, false)
                                            } else {
                                                (false, true)
                                            };
                                            cycle_template_orientation =
                                                Some((template.id, next.0, next.1));
                                        }
                                        if expression_packs.is_empty() {
                                            ui.add_enabled(
                                                false,
                                                ButtonStyle::primary("生成", palette),
                                            );
                                        } else if ui
                                            .add(ButtonStyle::primary("生成", palette))
                                            .on_hover_text("用所选表情包重新生成并同步成品角色")
                                            .clicked()
                                        {
                                            let chosen = self
                                                .variant_pack_choices
                                                .get(&template.id)
                                                .copied()
                                                .unwrap_or(expression_packs[0].id);
                                            compose_template = Some((template.id, chosen));
                                        }
                                    });
                                });
                            });
                        ui.add_space(SPACE_S);
                    }
                    ui.add_space(SPACE_S);
                }
                if character_page == CharacterSection::Products && !variants.is_empty() {
                    self.render_character_gallery(
                        ui,
                        ctx,
                        &variants,
                        palette,
                        &mut trash_variant,
                        &mut batch_trash_variants,
                    );
                }
                }
                if expression_mode && !expression_packs.is_empty() {
                    for pack in &expression_packs {
                        let suggested = pack
                            .items
                            .iter()
                            .filter(|item| visible_expression(item))
                            .count();
                        let ready = pack
                            .items
                            .iter()
                            .filter(|item| visible_expression(item) && item.preview_status == "ready")
                            .count();
                        let visible_items = pack
                            .items
                            .iter()
                            .filter(|item| visible_expression(item))
                            .collect::<Vec<_>>();
                        let expanded = self.expanded_expression_packs.contains(&pack.id);
                        glass_frame(palette, 20, Margin::same(16), GlassKind::Card)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(&pack.name)
                                                .font(FontId::new(16.0, FontKind::Strong.family())),
                                        );
                                        ui.label(
                                            RichText::new(format!(
                                                "{} 个源元件 · {} 个可用表情 · {} 个已预览 · {}",
                                                pack.items.len(),
                                                suggested,
                                                ready,
                                                pack.path
                                                    .file_name()
                                                    .and_then(|name| name.to_str())
                                                    .unwrap_or("FLA")
                                            ))
                                            .color(palette.muted)
                                            .size(12.0),
                                        );
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add(ButtonStyle::danger("移到回收站", palette))
                                            .clicked()
                                        {
                                            trash_expression_pack = Some(pack.id);
                                        }
                                        if ui
                                            .add(ButtonStyle::secondary("打开 FLA", palette))
                                            .clicked()
                                        {
                                            open_expression_pack = Some(pack.path.clone());
                                        }
                                        if pack.items.iter().any(|item| {
                                            item.suggested
                                                && item.preview_status == "missing"
                                        })
                                            && ui
                                                .add(ButtonStyle::primary(
                                                    "生成真实预览",
                                                    palette,
                                                ))
                                                .on_hover_text(
                                                    "由已打开的 Animate SequenceFX 面板在后台逐项导出透明帧",
                                                )
                                                .clicked()
                                        {
                                            queue_preview_pack = Some(pack.id);
                                        }
                                        if ui
                                            .add(ButtonStyle::secondary(
                                                if expanded {
                                                    "收起元件"
                                                } else {
                                                    "查看元件"
                                                },
                                                palette,
                                            ))
                                            .clicked()
                                        {
                                            toggle_expression_pack = Some(pack.id);
                                        }
                                    });
                                });
                                if expanded {
                                    ui.add_space(SPACE_S);
                                    ui.label(
                                        RichText::new(pack.path.display().to_string())
                                            .color(palette.faint)
                                            .size(11.0),
                                    );
                                    ui.add_space(SPACE_S);
                                    let available = ui.available_width();
                                    let gap = 10.0;
                                    let (columns, card_width) =
                                        responsive_grid(available, 180.0, gap);
                                    if visible_items.is_empty() {
                                        ui.label(
                                            RichText::new(
                                                "没有通过名称识别且预览成功的可用表情。",
                                            )
                                            .color(palette.muted),
                                        );
                                    }
                                    for row in visible_items.chunks(columns) {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = gap;
                                            for item in row {
                                                let thumbnail = self.ready_expression_thumbnail(item);
                                                if expression_item_card(
                                                    ui,
                                                    item,
                                                    thumbnail.as_ref(),
                                                    palette,
                                                    card_width,
                                                    stage_background,
                                                )
                                                .clicked()
                                                {
                                                    ctx.copy_text(item.symbol_name.clone());
                                                }
                                            }
                                        });
                                        ui.add_space(gap);
                                    }
                                }
                            });
                        ui.add_space(SPACE_S);
                    }
                    ui.add_space(SPACE_M);
                }
                if !expression_mode
                    && character_page == CharacterSection::Sources
                    && !classified_effects.is_empty()
                {
                    ui.label(
                        RichText::new("已归类为角色的序列素材")
                            .font(FontId::new(16.0, FontKind::Strong.family())),
                    );
                    ui.add_space(SPACE_S);
                    for row in classified_effects.chunks(4) {
                        ui.horizontal(|ui| {
                            for effect in row {
                                let thumbnail = self.thumbnails.get(&effect.id);
                                if effect_card(
                                    ui,
                                    effect,
                                    thumbnail,
                                    palette,
                                    220.0,
                                    stage_background,
                                )
                                .clicked()
                                {
                                    self.open_detail(effect.id, ctx);
                                }
                            }
                        });
                        ui.add_space(SPACE_M);
                    }
                }
            });
        self.fla_projects = projects;
        self.expression_packs = expression_packs;
        self.character_templates = templates;
        self.character_variants = all_variants;
        if let Some(path) = open_project {
            match std::process::Command::new("explorer").arg(&path).spawn() {
                Ok(_) => self.notify("已请求系统打开 FLA 工程。", false),
                Err(error) => self.notify(format!("无法打开 FLA：{error}"), true),
            }
        }
        if let Some(id) = trash_project {
            if let Some(library) = self.library.clone() {
                match library.move_fla_project_to_trash(id) {
                    Ok(()) => {
                        self.refresh();
                        self.notify("角色项目已移到回收站，源 FLA 未改动。", false);
                    }
                    Err(error) => self.notify(error.to_string(), true),
                }
            }
        }
        if let Some(path) = open_expression_pack {
            let _ = std::process::Command::new("explorer").arg(&path).spawn();
        }
        if let Some(id) = toggle_expression_pack {
            if !self.expanded_expression_packs.remove(&id) {
                self.expanded_expression_packs.insert(id);
            }
        }
        if let Some(id) = trash_expression_pack {
            if let Some(library) = self.library.clone() {
                match library.move_expression_pack_to_trash(id) {
                    Ok(()) => {
                        self.refresh();
                        self.notify("表情包已移到回收站，源 FLA 未改动。", false);
                    }
                    Err(error) => self.notify(error.to_string(), true),
                }
            }
        }
        if let Some(pack_id) = queue_preview_pack {
            if let Some(library) = self.library.clone() {
                match library.queue_expression_previews(pack_id) {
                    Ok(0) => self.notify("这个表情包没有待生成的真实预览。", false),
                    Ok(count) => {
                        self.refresh();
                        let auto_launch = self.settings.auto_launch_animate;
                        self.notify(
                            if auto_launch {
                                format!("已加入 {count} 个预览任务，正在唤起 Adobe Animate…")
                            } else {
                                format!(
                                    "已加入 {count} 个预览任务；请保持 Animate 的 SequenceFX 面板打开。"
                                )
                            },
                            false,
                        );
                        if auto_launch {
                            self.request_animate_launch();
                        }
                    }
                    Err(error) => self.notify(error.to_string(), true),
                }
            }
        }
        if let Some((template_id, pack_id)) = compose_template {
            if let Some(library) = self.library.clone() {
                match library.queue_character_variants(template_id, pack_id) {
                    Ok(0) => self.notify(
                        "这个表情包的可用成品已经完成；没有新增、失败或缺失项需要重新合成。",
                        false,
                    ),
                    Ok(count) => {
                        self.refresh();
                        let auto_launch = self.settings.auto_launch_animate;
                        self.notify(
                            if auto_launch {
                                format!(
                                    "已为 {count} 个新增或失败成品入队，已完成项保持不变；正在唤起 Animate…"
                                )
                            } else {
                                format!(
                                    "已仅为 {count} 个新增、失败或缺失成品加入任务；已完成项保持不变。"
                                )
                            },
                            false,
                        );
                        if auto_launch {
                            self.request_animate_launch();
                        }
                    }
                    Err(error) => self.notify(error.to_string(), true),
                }
            }
        }
        if let Some((template_id, name)) = rename_template {
            self.editing_character_template = Some((template_id, name));
        }
        if let Some((template_id, auto_orient, mirror)) = cycle_template_orientation {
            if let Some(library) = self.library.clone() {
                let mode = if auto_orient {
                    "自动识别"
                } else if mirror {
                    "水平翻转"
                } else {
                    "正向"
                };
                match library
                    .set_character_template_orientation(template_id, auto_orient, mirror)
                    .and_then(|()| library.rebuild_character_template_variants(template_id))
                {
                    Ok(count) => {
                        self.refresh();
                        self.notify(
                            if count > 0 {
                                format!(
                                    "已切换为{mode}，正在重新合成 {count} 个现有成品以同步角色库。"
                                )
                            } else {
                                format!("已切换为{mode}；之后生成的成品会使用该朝向。")
                            },
                            false,
                        );
                        if count > 0 && self.settings.auto_launch_animate {
                            self.request_animate_launch();
                        }
                    }
                    Err(error) => self.notify(error.to_string(), true),
                }
            }
        }
        if let Some(project_id) = discover_templates {
            if let Some(library) = self.library.clone() {
                let mut created = 0usize;
                let mut last_error = None;
                for action in self
                    .fla_projects
                    .iter()
                    .find(|project| project.id == project_id)
                    .map(|project| project.actions.clone())
                    .unwrap_or_default()
                {
                    match library.create_character_template(project_id, &action.symbol_name) {
                        Ok(_) => created += 1,
                        Err(error) => last_error = Some(error.to_string()),
                    }
                }
                self.refresh();
                if created > 0 {
                    self.notify(
                        format!("已建立或复用 {created} 个角色动作合成母版。"),
                        false,
                    );
                } else {
                    self.notify(
                        last_error
                            .unwrap_or_else(|| "没有找到内嵌已索引表情占位的角色动作。".into()),
                        true,
                    );
                }
            }
        }
        if let Some(id) = trash_variant {
            self.variant_selection.remove(&id);
            if self.variant_select_anchor == Some(id) {
                self.variant_select_anchor = None;
            }
            if let Some(library) = self.library.clone() {
                match library.move_character_variant_to_trash(id) {
                    Ok(()) => {
                        self.refresh();
                        self.notify("成品已移到回收站，源母版与表情包未改动。", false);
                    }
                    Err(error) => self.notify(error.to_string(), true),
                }
            }
        }
        if !batch_trash_variants.is_empty() {
            let ids: Vec<i64> = batch_trash_variants.to_vec();
            batch_trash_variants.clear();
            if let Some(library) = self.library.clone() {
                match library.move_character_variants_to_trash(&ids) {
                    Ok(moved) => {
                        self.variant_selection.clear();
                        self.variant_select_anchor = None;
                        self.variant_selection_mode = false;
                        self.refresh();
                        self.notify(
                            format!("已将 {moved} 个成品动作移到回收站，源母版与表情包未改动。"),
                            false,
                        );
                    }
                    Err(error) => self.notify(error.to_string(), true),
                }
            }
        }
    }

    fn render_character_gallery(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &Context,
        variants: &[&CharacterVariant],
        palette: Palette,
        trash_variant: &mut Option<i64>,
        batch_trash_variants: &mut Vec<i64>,
    ) {
        let groups = group_variants_by_character(variants);
        if groups.is_empty() {
            return;
        }
        if self
            .selected_character
            .as_ref()
            .is_none_or(|name| !groups.iter().any(|group| &group.name == name))
        {
            self.selected_character = Some(groups[0].name.clone());
        }
        if self
            .expanded_character
            .as_ref()
            .is_some_and(|name| !groups.iter().any(|group| &group.name == name))
        {
            self.expanded_character = None;
        }
        let mut selected_name = self
            .selected_character
            .clone()
            .unwrap_or_else(|| groups[0].name.clone());
        let mut selected_index = groups
            .iter()
            .position(|group| group.name == selected_name)
            .unwrap_or(0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("角色陈列廊")
                    .font(FontId::new(18.0, FontKind::Strong.family()))
                    .color(palette.text),
            );
            ui.label(
                RichText::new("左右拖动卡片或底座旋转角色 · 点击角色展开动作带")
                    .color(palette.muted)
                    .size(12.0),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!(
                        "{} 个角色 · {} 个成品动作",
                        groups.len(),
                        variants.len()
                    ))
                    .color(palette.faint)
                    .size(12.0),
                );
            });
        });
        ui.add_space(SPACE_XS);

        let width = ui.available_width();
        let stage_height = if width < 760.0 { 342.0 } else { 370.0 };
        let (stage_rect, _) =
            ui.allocate_exact_size(Vec2::new(width, stage_height), Sense::hover());
        let painter = ui.painter_at(stage_rect);
        let base_width = (width * 0.23).clamp(222.0, 268.0);
        let base_height = (base_width * 1.24).clamp(272.0, 332.0);
        let stage_center = egui::pos2(
            stage_rect.center().x,
            stage_rect.top() + stage_height * 0.47,
        );
        if groups.len() <= 1 {
            self.character_gallery_position = 0.0;
            self.character_gallery_dragging = false;
        } else {
            let (pointer_pos, primary_pressed, primary_down, pointer_delta) = ctx.input(|input| {
                (
                    input.pointer.interact_pos(),
                    input.pointer.primary_pressed(),
                    input.pointer.primary_down(),
                    input.pointer.delta(),
                )
            });
            let arrow_y = stage_rect.top() + stage_height * 0.49;
            let near_arrow = pointer_pos.is_some_and(|position| {
                (position.y - arrow_y).abs() < 34.0
                    && (position.x - stage_rect.left() < 54.0
                        || stage_rect.right() - position.x < 54.0)
            });
            if primary_pressed
                && pointer_pos.is_some_and(|position| stage_rect.contains(position))
                && !near_arrow
            {
                self.character_gallery_dragging = true;
            }
            if self.character_gallery_dragging {
                if primary_down && pointer_delta.x.abs() > 0.001 {
                    let drag_step = (base_width * 1.18).max(190.0);
                    self.character_gallery_position -= pointer_delta.x / drag_step;
                    let count = groups.len() as i64;
                    let nearest = self
                        .character_gallery_position
                        .round()
                        .rem_euclid(count as f32) as usize;
                    if nearest != selected_index {
                        selected_index = nearest;
                        selected_name = groups[selected_index].name.clone();
                        self.selected_character = Some(selected_name.clone());
                        if self.expanded_character.is_some() {
                            self.expanded_character = Some(selected_name.clone());
                        }
                    }
                    ctx.request_repaint();
                } else if !primary_down {
                    self.character_gallery_dragging = false;
                    ctx.request_repaint();
                }
            } else {
                let count = groups.len() as f32;
                let base_target = selected_index as f32;
                let target = base_target
                    + ((self.character_gallery_position - base_target) / count).round() * count;
                let difference = target - self.character_gallery_position;
                if difference.abs() > 0.001 {
                    let motion = self.motion_scale();
                    if motion <= 0.0 {
                        self.character_gallery_position = target;
                    } else {
                        let delta_time = ctx.input(|input| input.stable_dt).clamp(0.008, 0.05);
                        self.character_gallery_position +=
                            difference * (1.0 - (-delta_time * 12.0 / motion).exp());
                        ctx.request_repaint_after(Duration::from_millis(16));
                    }
                } else {
                    self.character_gallery_position = target;
                }
            }
        }
        let visual_position = self.character_gallery_position;
        if self.character_gallery_dragging {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if ctx
            .input(|input| input.pointer.hover_pos())
            .is_some_and(|position| stage_rect.contains(position))
        {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }
        let selected_tone = character_tone(&selected_name, palette);
        let glow_center = egui::pos2(
            stage_rect.center().x,
            stage_rect.top() + stage_height * 0.52,
        );
        paint_soft_glow(
            &painter,
            glow_center,
            stage_height * 0.78,
            selected_tone.glow.gamma_multiply(0.72),
        );
        let platform_center = egui::pos2(
            stage_rect.center().x,
            (stage_center.y + base_height * 0.48)
                .min(stage_rect.bottom() - base_width * 0.105)
                .max(stage_rect.bottom() - base_width * 0.16),
        );
        paint_character_platform(
            &painter,
            platform_center,
            (base_width * 1.26).clamp(250.0, 340.0),
            selected_tone,
            palette,
            visual_position,
            self.character_gallery_dragging,
        );
        // Soft contact shadow grounds the focused card so it does not float against the glow.
        paint_soft_glow(
            &painter,
            egui::pos2(stage_center.x, stage_center.y + base_height * 0.47),
            base_width * 0.66,
            palette.shadow.gamma_multiply(0.34),
        );
        let spacing_factor = if groups.len() <= 2 {
            1.08
        } else if groups.len() == 3 {
            1.04
        } else {
            1.01
        };
        let spacing = base_width * spacing_factor;

        let mut visible = groups
            .iter()
            .enumerate()
            .map(|(index, _)| {
                let count = groups.len() as f32;
                let raw = index as f32 - visual_position;
                (index, raw - (raw / count).round() * count)
            })
            .filter(|(_, offset)| offset.abs() < 1.62)
            .collect::<Vec<_>>();
        visible.sort_by(|left, right| {
            right
                .1
                .abs()
                .partial_cmp(&left.1.abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let mut missing_preview = false;
        for (index, offset) in visible {
            let distance = offset.abs();
            let scale = 1.0 / (1.0 + distance * 0.30);
            let card_width = base_width * scale;
            let card_height = base_height * scale;
            let card_center = egui::pos2(
                stage_center.x + offset * spacing,
                stage_center.y + distance * 13.0,
            );
            let rect =
                egui::Rect::from_center_size(card_center, Vec2::new(card_width, card_height));
            let response = ui
                .interact(
                    rect,
                    ui.id().with(("character-stage-card", index)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let hovered = response.hovered();
            let hover_amount = ui.ctx().animate_bool_with_time(
                ui.id().with(("character-stage-hover", index)),
                hovered,
                motion_time(ctx, 0.16),
            );
            let is_center = distance < 0.24;
            let group = &groups[index];
            let tone = character_tone(&group.name, palette);
            let opacity = (1.0 - distance * 0.14).clamp(0.76, 1.0);
            // Only visible gallery cards request preview textures.
            let representative = group
                .variants
                .iter()
                .find(|variant| variant.preview_status == "ready")
                .copied()
                .unwrap_or(group.variants[0]);
            let preview_texture = self.ready_variant_thumbnail(representative);
            if preview_texture.is_none() {
                missing_preview = true;
            }

            if is_center {
                paint_character_surface(&painter, rect, 24.0, palette, tone, hover_amount, true);
                let preview = egui::Rect::from_min_size(
                    rect.min + Vec2::new(card_width * 0.055, card_height * 0.075),
                    Vec2::new(card_width * 0.89, card_height * 0.635),
                );
                painter.rect_filled(preview, 18.0, tone.preview);
                painter.rect_stroke(
                    preview.shrink(0.5),
                    17.5,
                    Stroke::new(
                        1.0_f32,
                        Color32::from_rgba_unmultiplied(
                            tone.base.r(),
                            tone.base.g(),
                            tone.base.b(),
                            62,
                        ),
                    ),
                    egui::StrokeKind::Inside,
                );
                paint_gallery_image(
                    &painter,
                    preview,
                    preview_texture.as_ref(),
                    &group.name,
                    tone.base,
                    false,
                    0.0,
                    1.0,
                );
                painter.text(
                    egui::pos2(rect.left() + 18.0, preview.bottom() + 12.0),
                    Align2::LEFT_TOP,
                    truncate_text(&group.name, (card_width - 36.0) / 18.0),
                    FontId::new(18.0, FontKind::Strong.family()),
                    palette.text,
                );
                let action_summary = group_action_summary(&group.variants);
                painter.text(
                    egui::pos2(rect.left() + 18.0, preview.bottom() + 42.0),
                    Align2::LEFT_TOP,
                    action_summary,
                    FontId::proportional(12.0),
                    palette.muted,
                );
                let expanded = self.expanded_character.as_deref() == Some(group.name.as_str());
                painter.text(
                    egui::pos2(rect.left() + 18.0, rect.bottom() - 20.0),
                    Align2::LEFT_BOTTOM,
                    if expanded {
                        "已展开 · 点击卡片收起"
                    } else {
                        "点击展开动作"
                    },
                    FontId::proportional(11.0),
                    tone.base,
                );
            } else {
                let sign = offset.signum();
                let tilt = card_height * 0.045 * distance.min(1.35);
                let body = perspective_points(rect, tilt, sign);
                let far_shadow = body.map(|point| point + Vec2::new(0.0, 14.0));
                let near_shadow = body.map(|point| point + Vec2::new(0.0, 7.0));
                paint_quad_fill(&painter, far_shadow, palette.shadow.gamma_multiply(0.22));
                paint_quad_fill(&painter, near_shadow, palette.shadow.gamma_multiply(0.34));
                paint_quad_fill(
                    &painter,
                    body,
                    with_opacity(
                        tone.surface.lerp_to_gamma(tone.surface_hover, hover_amount),
                        opacity,
                    ),
                );
                paint_quad_outline(
                    &painter,
                    body,
                    Stroke::new(
                        1.0_f32,
                        Color32::from_rgba_unmultiplied(
                            tone.base.r(),
                            tone.base.g(),
                            tone.base.b(),
                            ((88.0 + 62.0 * hover_amount) * opacity).round() as u8,
                        ),
                    ),
                );
                let preview = egui::Rect::from_min_size(
                    rect.min + Vec2::new(card_width * 0.07, card_height * 0.08),
                    Vec2::new(card_width * 0.86, card_height * 0.625),
                );
                let preview_points = perspective_points(preview, tilt * 0.74, sign);
                paint_quad_fill(
                    &painter,
                    preview_points,
                    with_opacity(tone.preview, opacity),
                );
                paint_quad_outline(
                    &painter,
                    preview_points,
                    Stroke::new(
                        1.0_f32,
                        Color32::from_rgba_unmultiplied(
                            tone.base.r(),
                            tone.base.g(),
                            tone.base.b(),
                            (58.0 * opacity) as u8,
                        ),
                    ),
                );
                paint_gallery_image(
                    &painter,
                    preview,
                    preview_texture.as_ref(),
                    &group.name,
                    tone.base,
                    true,
                    tilt * 0.76,
                    sign * opacity,
                );
                painter.text(
                    egui::pos2(rect.left() + 12.0, preview.bottom() + 10.0),
                    Align2::LEFT_TOP,
                    truncate_text(&group.name, (card_width - 24.0) / 14.0),
                    FontId::new(14.0, FontKind::Strong.family()),
                    with_opacity(palette.text, opacity),
                );
                painter.text(
                    egui::pos2(rect.left() + 12.0, preview.bottom() + 32.0),
                    Align2::LEFT_TOP,
                    format!("{} 个动作", group.variants.len()),
                    FontId::proportional(11.0),
                    with_opacity(palette.muted, opacity),
                );
            }

            if response.clicked() {
                if is_center && self.expanded_character.as_deref() == Some(group.name.as_str()) {
                    self.expanded_character = None;
                } else {
                    self.selected_character = Some(group.name.clone());
                    self.expanded_character = Some(group.name.clone());
                    self.reveal_character_actions = true;
                }
                ctx.request_repaint();
            }
        }
        if missing_preview {
            ctx.request_repaint_after(Duration::from_millis(120));
        }

        if groups.len() > 1 {
            for (direction, enabled) in [
                (-1_i32, selected_index > 0),
                (1_i32, selected_index + 1 < groups.len()),
            ] {
                let center = egui::pos2(
                    if direction < 0 {
                        stage_rect.left() + 24.0
                    } else {
                        stage_rect.right() - 24.0
                    },
                    stage_rect.top() + stage_height * 0.49,
                );
                let button_rect = egui::Rect::from_center_size(center, Vec2::splat(38.0));
                let response = ui
                    .interact(
                        button_rect,
                        ui.id().with(("character-stage-arrow", direction)),
                        Sense::click(),
                    )
                    .on_hover_cursor(if enabled {
                        egui::CursorIcon::PointingHand
                    } else {
                        egui::CursorIcon::Default
                    });
                let fill = if !enabled {
                    palette.panel
                } else if response.hovered() {
                    palette.hover
                } else {
                    palette.raised
                };
                painter.circle_filled(center, 19.0, fill);
                painter.circle_stroke(center, 19.0, Stroke::new(1.0_f32, palette.glass_border));
                let color = if enabled { palette.text } else { palette.faint };
                let reach = 5.0;
                let tip_x = center.x + if direction < 0 { -reach } else { reach };
                let joint_x = center.x + if direction < 0 { reach } else { -reach };
                painter.line_segment(
                    [
                        egui::pos2(joint_x, center.y - 5.0),
                        egui::pos2(tip_x, center.y),
                    ],
                    Stroke::new(1.6_f32, color),
                );
                painter.line_segment(
                    [
                        egui::pos2(tip_x, center.y),
                        egui::pos2(joint_x, center.y + 5.0),
                    ],
                    Stroke::new(1.6_f32, color),
                );
                if enabled && response.clicked() {
                    let next_index = (selected_index as i32 + direction)
                        .clamp(0, groups.len() as i32 - 1)
                        as usize;
                    let next_name = groups[next_index].name.clone();
                    self.selected_character = Some(next_name.clone());
                    if self.expanded_character.is_some() {
                        self.expanded_character = Some(next_name);
                        self.reveal_character_actions = true;
                    }
                    ctx.request_repaint();
                }
            }
        }

        let Some(expanded_name) = self.expanded_character.clone() else {
            ui.add_space(SPACE_S);
            return;
        };
        let Some(group) = groups.iter().find(|group| group.name == expanded_name) else {
            return;
        };
        let actions = group.variants.clone();
        let action_ids = actions
            .iter()
            .map(|variant| variant.id)
            .collect::<HashSet<_>>();
        self.variant_selection.retain(|id| action_ids.contains(id));
        if self
            .variant_select_anchor
            .is_some_and(|id| !action_ids.contains(&id))
        {
            self.variant_select_anchor = None;
        }
        if actions.is_empty() {
            self.variant_selection_mode = false;
        }
        let all_selected = !actions.is_empty()
            && actions
                .iter()
                .all(|variant| self.variant_selection.contains(&variant.id));
        let selected_count = actions
            .iter()
            .filter(|variant| self.variant_selection.contains(&variant.id))
            .count();
        let selecting = self.variant_selection_mode;
        let keyboard_free = !ctx.wants_keyboard_input();
        let (ctrl_held, shift_held, select_all_pressed, delete_pressed, escape_pressed) = ctx
            .input(|input| {
                (
                    input.modifiers.command || input.modifiers.ctrl,
                    input.modifiers.shift,
                    keyboard_free && input.modifiers.command && input.key_pressed(egui::Key::A),
                    keyboard_free && input.key_pressed(egui::Key::Delete),
                    keyboard_free && input.key_pressed(egui::Key::Escape),
                )
            });
        let mut toggle_selection_mode = false;
        let mut select_all_action = false;
        let mut clear_selection_action = false;
        let mut delete_action = false;
        let mut close_tray = false;

        let tone = character_tone(&group.name, palette);
        ui.add_space(SPACE_S);
        let tray = glass_frame(palette, 22, Margin::same(16), GlassKind::Card).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(&group.name)
                        .font(FontId::new(17.0, FontKind::Strong.family()))
                        .color(palette.text),
                );
                ui.label(
                    RichText::new(format!("{} 个成品动作", actions.len()))
                        .color(palette.muted)
                        .size(12.0),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(ButtonStyle::secondary("收起", palette)).clicked() {
                        close_tray = true;
                    }
                    if self.variant_selection_mode {
                        if ui.add(ButtonStyle::secondary("完成", palette)).clicked() {
                            toggle_selection_mode = true;
                        }
                        let delete_label = if selected_count > 0 {
                            format!("移到回收站（{selected_count}）")
                        } else {
                            "移到回收站".to_string()
                        };
                        if ui
                            .add_enabled(
                                selected_count > 0,
                                ButtonStyle::danger(&delete_label, palette),
                            )
                            .on_hover_text("移到回收站后可随时恢复；Delete 键同样有效")
                            .clicked()
                        {
                            delete_action = true;
                        }
                        if ui
                            .add(ButtonStyle::secondary(
                                if all_selected { "取消全选" } else { "全选" },
                                palette,
                            ))
                            .clicked()
                        {
                            if all_selected {
                                clear_selection_action = true;
                            } else {
                                select_all_action = true;
                            }
                        }
                    } else if ui
                        .add(ButtonStyle::secondary("批量选择", palette))
                        .on_hover_text("Ctrl+点击可快速多选；支持 Ctrl+A 全选、Delete 移到回收站")
                        .clicked()
                    {
                        toggle_selection_mode = true;
                    }
                });
            });
            ui.horizontal(|ui| {
                let hint = if selecting {
                    format!(
                        "已选 {selected_count} / {} · Ctrl+点击多选 · Shift+点击连选 · Ctrl+A 全选 · Delete 移到回收站 · Esc 退出",
                        actions.len()
                    )
                } else {
                    "横向动作带：拖动卡片或使用滚轮；卡片默认显示静态首帧。".to_string()
                };
                ui.label(RichText::new(hint).color(palette.faint).size(11.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(if selecting {
                            "单击卡片切换选中状态"
                        } else {
                            "右键可打开成品 FLA 或移到回收站 · Ctrl+点击可快速多选"
                        })
                        .color(palette.faint)
                        .size(11.0),
                    );
                });
            });
            ui.add_space(SPACE_M);
            let wheel_rect =
                egui::Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), 228.0));
            let strip_width =
                actions.len() as f32 * 236.0 + actions.len().saturating_sub(1) as f32 * 12.0;
            if strip_width > ui.available_width() && ui.rect_contains_pointer(wheel_rect) {
                ui.ctx().input_mut(|input| {
                    if input.smooth_scroll_delta.y.abs() > input.smooth_scroll_delta.x.abs() {
                        input.smooth_scroll_delta.x += input.smooth_scroll_delta.y;
                        input.smooth_scroll_delta.y = 0.0;
                    }
                });
            }
            ScrollArea::horizontal()
                .id_salt(("character-action-strip", group.name.as_str()))
                .drag_to_scroll(true)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        for variant in &actions {
                            let thumbnail = self.ready_variant_thumbnail(variant);
                            let selected = self.variant_selection.contains(&variant.id);
                            let response = variant_card(
                                ui,
                                variant,
                                thumbnail.as_ref(),
                                palette,
                                236.0,
                                tone,
                                &group.name,
                                selected,
                                selecting,
                            );
                            if response.clicked() {
                                if selecting || ctrl_held || shift_held {
                                    if shift_held {
                                        if let Some(anchor) = self.variant_select_anchor {
                                            if let (Some(anchor_index), Some(target_index)) = (
                                                actions
                                                    .iter()
                                                    .position(|item| item.id == anchor),
                                                actions
                                                    .iter()
                                                    .position(|item| item.id == variant.id),
                                            ) {
                                                let (low, high) = if anchor_index <= target_index {
                                                    (anchor_index, target_index)
                                                } else {
                                                    (target_index, anchor_index)
                                                };
                                                for item in &actions[low..=high] {
                                                    self.variant_selection.insert(item.id);
                                                }
                                            } else {
                                                self.variant_selection.insert(variant.id);
                                                self.variant_select_anchor = Some(variant.id);
                                            }
                                        } else {
                                            self.variant_selection.insert(variant.id);
                                            self.variant_select_anchor = Some(variant.id);
                                        }
                                    } else {
                                        if !self.variant_selection.remove(&variant.id) {
                                            self.variant_selection.insert(variant.id);
                                        }
                                        self.variant_select_anchor = Some(variant.id);
                                    }
                                    self.variant_selection_mode = true;
                                } else {
                                    ctx.copy_text(variant.symbol_name.clone());
                                }
                            }
                            response.context_menu(|ui| {
                                ui.label(RichText::new(&variant.name).color(palette.muted));
                                ui.separator();
                                if ui
                                    .button("打开成品 FLA（手动调整）")
                                    .on_hover_text(
                                        "打开软件管理的成品文件；在 Animate 中修改并保存后，角色库会自动同步预览",
                                    )
                                    .clicked()
                                {
                                    match std::process::Command::new("explorer")
                                        .arg(&variant.output_path)
                                        .spawn()
                                    {
                                        Ok(_) => self.notify(
                                            format!(
                                                "已打开成品“{}”；修改后保存同一个 FLA 即可自动同步。",
                                                variant.name
                                            ),
                                            false,
                                        ),
                                        Err(error) => self.notify(
                                            format!("无法打开成品 FLA：{error}"),
                                            true,
                                        ),
                                    }
                                    ui.close_menu();
                                }
                                if ui.button("移到回收站").clicked() {
                                    *trash_variant = Some(variant.id);
                                    ui.close_menu();
                                }
                            });
                        }
                    });
                });
        });

        if close_tray {
            self.expanded_character = None;
            self.variant_selection.clear();
            self.variant_select_anchor = None;
            self.variant_selection_mode = false;
        }
        if escape_pressed {
            self.variant_selection_mode = false;
            self.variant_selection.clear();
            self.variant_select_anchor = None;
        }
        if toggle_selection_mode {
            if self.variant_selection_mode {
                self.variant_selection_mode = false;
                self.variant_selection.clear();
                self.variant_select_anchor = None;
            } else {
                self.variant_selection_mode = true;
            }
        }
        if select_all_action || (select_all_pressed && !all_selected) {
            self.variant_selection
                .extend(actions.iter().map(|variant| variant.id));
            self.variant_select_anchor = actions.first().map(|variant| variant.id);
            self.variant_selection_mode = true;
        } else if select_all_pressed && all_selected {
            self.variant_selection.clear();
            self.variant_select_anchor = None;
        }
        if clear_selection_action {
            self.variant_selection.clear();
            self.variant_select_anchor = None;
        }
        if delete_action || (delete_pressed && !self.variant_selection.is_empty()) {
            batch_trash_variants.extend(self.variant_selection.iter().copied());
            self.variant_selection.clear();
            self.variant_select_anchor = None;
            self.variant_selection_mode = false;
        }
        if self.reveal_character_actions {
            ui.scroll_to_rect(tray.response.rect, Some(Align::Max));
            self.reveal_character_actions = false;
        }
        ui.add_space(SPACE_M);
    }

    fn render_background_library(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &Context,
        classified_effects: Vec<Effect>,
    ) {
        let palette = self.palette;
        let stage_background = self.settings.default_stage_background;
        if self.filtered_background_count() == 0 && classified_effects.is_empty() {
            ui.add_space(SPACE_2XL * 2.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("还没有背景素材")
                        .font(FontId::new(19.0, FontKind::Strong.family())),
                );
                ui.add_space(SPACE_S);
                ui.label(
                    RichText::new("可选择几张图片，或直接索引整个背景文件夹；原图保留在原位置。")
                        .color(palette.muted),
                );
                ui.add_space(SPACE_L);
                ui.horizontal(|ui| {
                    if ui
                        .add(ButtonStyle::primary("导入文件夹", palette))
                        .clicked()
                    {
                        self.add_background_folder_dialog();
                    }
                    if ui
                        .add(ButtonStyle::secondary("选择图片", palette))
                        .clicked()
                    {
                        self.add_background_files_dialog();
                    }
                });
            });
            return;
        }

        let all_backgrounds = std::mem::take(&mut self.backgrounds);
        let query = self.search.trim().to_lowercase();
        let backgrounds = all_backgrounds
            .iter()
            .filter(|asset| self.background_matches(asset, &query))
            .collect::<Vec<_>>();
        let mut edit_id: Option<i64> = None;
        let mut open_effect: Option<i64> = None;
        ScrollArea::vertical()
            .id_salt("background_library_scroll")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                let available = ui.available_width();
                let gap = 12.0;
                let (columns, card_width) = responsive_grid(available, 220.0, gap);
                for row in backgrounds.chunks(columns) {
                    let row_near_view = ui.cursor().min.y <= ui.clip_rect().max.y + 260.0
                        && ui.cursor().min.y + 240.0 >= ui.clip_rect().min.y - 260.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for asset in row {
                            if row_near_view {
                                self.request_background_thumbnail(asset);
                            }
                            let thumbnail = self.thumbnails.get(&(-asset.id));
                            if background_card(ui, asset, thumbnail, palette, card_width).clicked()
                            {
                                edit_id = Some(asset.id);
                            }
                        }
                    });
                    ui.add_space(gap);
                }
                if !classified_effects.is_empty() {
                    ui.add_space(SPACE_L);
                    ui.label(
                        RichText::new("已归类为背景的序列素材")
                            .font(FontId::new(16.0, FontKind::Strong.family())),
                    );
                    ui.add_space(SPACE_S);
                    for row in classified_effects.chunks(columns) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for effect in row {
                                let thumbnail = self.thumbnails.get(&effect.id);
                                if effect_card(
                                    ui,
                                    effect,
                                    thumbnail,
                                    palette,
                                    card_width,
                                    stage_background,
                                )
                                .clicked()
                                {
                                    open_effect = Some(effect.id);
                                }
                            }
                        });
                        ui.add_space(gap);
                    }
                }
            });
        self.backgrounds = all_backgrounds;
        if let Some(id) = edit_id {
            if id > 0 {
                if let Some(asset) = self.backgrounds.iter().find(|asset| asset.id == id) {
                    self.editing_background = Some((id, BackgroundForm::from_asset(asset)));
                }
            }
        }
        if let Some(id) = open_effect {
            self.open_detail(id, ctx);
        }
    }

    fn handle_dropped_files(&mut self, ctx: &Context) {
        if self.library.is_none() || self.review.is_some() {
            return;
        }
        let dropped = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .filter_map(|file| file.path.clone())
                .collect::<Vec<_>>()
        });
        if !dropped.is_empty() {
            if self.view == MainView::Detail {
                self.close_detail();
            }
            self.scan_and_review(dropped);
        }
    }
}

impl eframe::App for SequenceFxApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let dt = (now - self.last_frame_time).as_secs_f32().min(0.1);
        self.last_frame_time = now;
        self.drain_events(ctx);
        self.drain_decoders(ctx);
        self.handle_dropped_files(ctx);
        let now_epoch_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let has_character_work = self
            .expression_packs
            .iter()
            .flat_map(|pack| pack.items.iter())
            .any(|item| matches!(item.preview_status.as_str(), "queued" | "rendering"))
            || self.character_variants.iter().any(|variant| {
                matches!(variant.preview_status.as_str(), "queued" | "rendering")
                    || (variant.preview_status == "missing"
                        && now_epoch_ms.saturating_sub(variant.updated_at) < 30_000)
            });
        if has_character_work && self.last_disk_refresh.elapsed() >= Duration::from_millis(650) {
            self.last_disk_refresh = Instant::now();
            self.refresh();
        }
        if self.library.is_some() && self.last_output_scan.elapsed() >= Duration::from_secs(1) {
            self.last_output_scan = Instant::now();
            if let Some(library) = self.library.clone() {
                match library.queue_modified_variant_previews() {
                    Ok(count) if count > 0 => {
                        self.refresh();
                        self.notify(
                            format!(
                                "检测到 {count} 个成品在 Animate 中手动调整，正在更新角色库预览。"
                            ),
                            false,
                        );
                        ctx.request_repaint_after(Duration::from_millis(650));
                    }
                    _ => {}
                }
            }
        }
        if let Some(preview) = &mut self.preview {
            preview.advance(dt);
        }
        if let Some(toast) = &self.toast {
            if Instant::now() >= toast.expires {
                self.toast = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
        // Cards stay on their first frame; only the detail preview and active jobs advance.
        if self.scanning
            || self.importing
            || self.exporting
            || self.animate_launching
            || self.preview.as_ref().is_some_and(|p| p.playing)
        {
            ctx.request_repaint_after(Duration::from_millis(32));
        } else if has_character_work {
            ctx.request_repaint_after(Duration::from_millis(150));
        } else if self.library.is_some() {
            // Keep the lightweight managed-FLA fingerprint scan alive even when the window is
            // idle or the user is editing a product in Animate on another page.
            ctx.request_repaint_after(Duration::from_secs(1));
        }

        ctx.data_mut(|data| {
            data.insert_temp(Id::new("sfx-motion-scale"), self.motion_scale());
        });
        paint_ambient_background(ctx, self.palette);
        self.render_top(ctx);
        if self.library.is_some() {
            self.render_main(ctx);
            self.render_toast(ctx);
            self.render_review(ctx);
            self.render_purge_confirm(ctx);
            self.render_background_editor(ctx);
            self.render_background_import_confirm(ctx);
            self.render_character_template_rename(ctx);
        } else {
            self.render_empty_library(ctx);
        }
    }
}

impl SequenceFxApp {
    /// 0.0 disables motion; otherwise a multiplier around 1.0 for animation durations.
    fn motion_scale(&self) -> f32 {
        if self.settings.animations {
            self.settings.animation_scale.clamp(0.5, 1.5)
        } else {
            0.0
        }
    }

    fn set_theme(&mut self, ctx: &Context, theme: ThemeKind) {
        if self.settings.theme == theme {
            return;
        }
        self.settings.theme = theme;
        self.settings.save();
        self.palette = apply_theme(ctx, theme);
        ctx.request_repaint();
    }

    fn select_category(&mut self, category: Option<AssetCategory>) {
        self.view = MainView::Library;
        self.category_filter = category;
        self.character_filter = None;
        self.background_filter = None;
        self.season_filter = None;
        self.active_tag = None;
        self.favorites_only = false;
        self.close_detail();
        self.refresh();
    }

    fn select_expressions(&mut self) {
        self.close_detail();
        self.category_filter = None;
        self.active_tag = None;
        self.favorites_only = false;
        self.view = MainView::Expressions;
        self.refresh();
    }

    fn select_trash(&mut self) {
        self.close_detail();
        self.view = MainView::Trash;
        self.refresh();
    }

    fn select_settings(&mut self) {
        self.close_detail();
        self.view = MainView::Settings;
        self.settings_usage = None;
        self.animate_path_checked = false;
        self.refresh();
    }

    fn render_top(&mut self, ctx: &Context) {
        let palette = self.palette;
        egui::TopBottomPanel::top("app_top")
            .exact_height(88.0)
            .frame(
                Frame::new()
                    .fill(Color32::TRANSPARENT)
                    .inner_margin(Margin {
                        left: 16,
                        right: 16,
                        top: 12,
                        bottom: 8,
                    }),
            )
            .show(ctx, |ui| {
                let outer_width = ui.available_width();
                glass_frame(
                    palette,
                    24,
                    Margin::symmetric(16, 11),
                    GlassKind::Shell,
                )
                .show(ui, |ui| {
                    ui.set_width((outer_width - 34.0).max(0.0));
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.label(
                                RichText::new("Sequence")
                                    .font(FontId::new(18.0, FontKind::Strong.family()))
                                    .color(palette.text),
                            );
                            ui.label(
                                RichText::new("FX")
                                    .font(FontId::new(18.0, FontKind::Strong.family()))
                                    .color(palette.accent),
                            );
                        });
                        let (dot_rect, dot_response) =
                            ui.allocate_exact_size(Vec2::new(10.0, 22.0), Sense::hover());
                        ui.painter()
                            .circle_filled(dot_rect.center(), 3.0, palette.success);
                        dot_response.on_hover_text(
                            "生成预览或成品时会自动唤起 Animate 与 SequenceFX 面板，并执行预览与合成任务",
                        );
                        if ui.available_width() > 1020.0 {
                            ui.label(
                                RichText::new("动画素材工作台")
                                    .color(palette.muted)
                                    .size(12.0),
                            );
                        }
                        ui.add_space(12.0);

                        let tabs = [
                            (
                                "特效",
                                self.view == MainView::Library
                                    && self.category_filter == Some(AssetCategory::Effect),
                                0,
                            ),
                            (
                                "角色",
                                self.view == MainView::Library
                                    && self.category_filter == Some(AssetCategory::Character),
                                1,
                            ),
                            ("表情包", self.view == MainView::Expressions, 2),
                            (
                                "背景",
                                self.view == MainView::Library
                                    && self.category_filter == Some(AssetCategory::Background),
                                3,
                            ),
                            ("回收站", self.view == MainView::Trash, 4),
                            ("设置", self.view == MainView::Settings, 5),
                        ];
                        let track_slot = ui.painter().add(egui::Shape::Noop);
                        let pill_shadow_slot = ui.painter().add(egui::Shape::Noop);
                        let pill_slot = ui.painter().add(egui::Shape::Noop);
                        let mut tabs_union: Option<egui::Rect> = None;
                        let mut selected_rect: Option<egui::Rect> = None;
                        for (label, selected, index) in tabs {
                            let (rect, response) = nav_tab(ui, label, selected, palette);
                            tabs_union = Some(match tabs_union {
                                Some(union) => union.union(rect),
                                None => rect,
                            });
                            if selected {
                                selected_rect = Some(rect);
                            }
                            if response.clicked() {
                                match index {
                                    0 => self.select_category(Some(AssetCategory::Effect)),
                                    1 => self.select_category(Some(AssetCategory::Character)),
                                    2 => self.select_expressions(),
                                    3 => self.select_category(Some(AssetCategory::Background)),
                                    4 => self.select_trash(),
                                    _ => self.select_settings(),
                                }
                            }
                        }
                        if let Some(union) = tabs_union {
                            let track_rect = union.expand2(Vec2::new(6.0, 4.0));
                            let mut track = egui::epaint::RectShape::filled(
                                track_rect,
                                16.0,
                                palette.canvas,
                            );
                            track.stroke = Stroke::new(1.0_f32, palette.glass_border);
                            track.stroke_kind = egui::StrokeKind::Inside;
                            ui.painter().set(track_slot, track);
                        }
                        if let Some(rect) = selected_rect {
                            let animation_time = motion_time(ui.ctx(), 0.24);
                            let x = ui.ctx().animate_value_with_time(
                                Id::new("nav-pill-x"),
                                rect.left(),
                                animation_time,
                            );
                            let width = ui.ctx().animate_value_with_time(
                                Id::new("nav-pill-width"),
                                rect.width(),
                                animation_time,
                            );
                            let pill_rect = egui::Rect::from_min_size(
                                egui::pos2(x, rect.top()),
                                Vec2::new(width, rect.height()),
                            );
                            let mut shadow = egui::epaint::RectShape::filled(
                                pill_rect.translate(Vec2::new(0.0, 2.0)),
                                12.0,
                                palette.shadow.gamma_multiply(0.32),
                            );
                            shadow.blur_width = 8.0;
                            ui.painter().set(pill_shadow_slot, shadow);
                            let mut shape =
                                egui::epaint::RectShape::filled(pill_rect, 12.0, palette.selected);
                            shape.stroke =
                                Stroke::new(1.0_f32, palette.accent.gamma_multiply(0.28));
                            shape.stroke_kind = egui::StrokeKind::Inside;
                            ui.painter().set(pill_slot, shape);
                        }

                        let compact = outer_width < 980.0;
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let current_theme = self.palette.theme;
                            if theme_switch_button(ui, current_theme, palette)
                                .on_hover_text(format!(
                                    "当前主题：{} · 点击切换到 {}",
                                    current_theme.label(),
                                    current_theme.next().label()
                                ))
                                .clicked()
                            {
                                let next = current_theme.next();
                                self.set_theme(ctx, next);
                                self.notify(format!("已切换主题：{}", next.label()), false);
                            }
                            if !compact
                                && ui
                                    .add(ButtonStyle::glass("素材库", palette))
                                    .on_hover_text("打开或创建另一个独立素材库目录")
                                    .clicked()
                            {
                                self.choose_library();
                            }
                            if !matches!(
                                self.view,
                                MainView::Detail | MainView::Trash | MainView::Settings
                            ) {
                                let reserved = if compact { 76.0 } else { 196.0 };
                                let minimum = if compact { 96.0 } else { 120.0 };
                                let search_width =
                                    (ui.available_width() - reserved).clamp(minimum, 220.0);
                                glass_frame(
                                    palette,
                                    14,
                                    Margin::symmetric(10, 4),
                                    GlassKind::Control,
                                )
                                .show(ui, |ui| {
                                    ui.add(
                                        TextEdit::singleline(&mut self.search)
                                            .frame(false)
                                            .hint_text("搜索当前页面")
                                            .desired_width(search_width),
                                    );
                                });
                            }
                        });
                    });
                });
            });
    }

    fn render_main(&mut self, ctx: &Context) {
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(Color32::TRANSPARENT)
                    .inner_margin(Margin {
                        left: 16,
                        right: 16,
                        top: 0,
                        bottom: 16,
                    }),
            )
            .show(ctx, |ui| {
                let rect = ui.available_rect_before_wrap();
                if rect.width() < 2.0 || rect.height() < 2.0 {
                    return;
                }
                let palette = self.palette;
                paint_glass_panel(
                    ui.painter(),
                    rect,
                    26.0,
                    palette,
                    palette.canvas_glass,
                    28.0,
                );
                let inner = rect.shrink(24.0);
                let mut content_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(inner)
                        .layout(Layout::top_down(Align::Min)),
                );
                content_ui.set_clip_rect(inner);
                match self.view {
                    MainView::Library | MainView::Expressions => {
                        self.render_library_grid(&mut content_ui, ctx)
                    }
                    MainView::Detail => self.render_detail(&mut content_ui, ctx),
                    MainView::Trash => self.render_trash(&mut content_ui),
                    MainView::Settings => self.render_settings(&mut content_ui, ctx),
                }
                let _ = ui.allocate_rect(rect, Sense::hover());
            });
    }

    fn render_library_grid(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        self.ensure_thumbnails();
        let palette = self.palette;
        let stage_background = self.settings.default_stage_background;
        let query = self.search.trim().to_lowercase();
        let filtered_effect_count = self
            .effects
            .iter()
            .filter(|effect| self.effect_matches(effect, &query))
            .count();
        let fla_count = self.filtered_fla_action_count();
        let expression_count = self
            .expression_packs
            .iter()
            .map(|pack| {
                pack.items
                    .iter()
                    .filter(|item| visible_expression(item))
                    .count()
            })
            .sum::<usize>();
        let variant_count = self.filtered_character_variant_count();
        let background_count = self.filtered_background_count();
        let display_count = if self.view == MainView::Expressions {
            expression_count
        } else {
            match self.category_filter {
                Some(AssetCategory::Character) => filtered_effect_count + fla_count + variant_count,
                Some(AssetCategory::Background) => filtered_effect_count + background_count,
                Some(AssetCategory::Effect) => filtered_effect_count,
                None => {
                    self.effects.len()
                        + self
                            .fla_projects
                            .iter()
                            .map(|project| project.actions.len())
                            .sum::<usize>()
                        + expression_count
                        + variant_count
                        + self.backgrounds.len()
                }
            }
        };
        ui.horizontal(|ui| {
            let title = if self.view == MainView::Expressions {
                "表情包".to_string()
            } else if self.search.trim().is_empty() {
                if self.favorites_only {
                    "收藏".to_string()
                } else if let Some(tag) = &self.active_tag {
                    format!("标签 · {tag}")
                } else {
                    match self.category_filter {
                        Some(category) => category_label(category).to_string(),
                        None => "全部素材".to_string(),
                    }
                }
            } else {
                format!("“{}”的结果", self.search.trim())
            };
            ui.label(
                RichText::new(title)
                    .font(FontId::new(26.0, FontKind::Strong.family()))
                    .color(palette.text),
            );
            glass_frame(palette, 11, Margin::symmetric(9, 3), GlassKind::Control).show(ui, |ui| {
                ui.label(
                    RichText::new(format!("{display_count} 项"))
                        .color(palette.muted)
                        .size(12.0),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.view == MainView::Expressions {
                    if ui
                        .add(ButtonStyle::primary("添加表情包", palette))
                        .clicked()
                    {
                        self.add_expression_packs_dialog();
                    }
                } else {
                    match self.category_filter {
                        Some(AssetCategory::Character) => match self.character_section {
                            CharacterSection::Templates => {
                                if ui
                                    .add(ButtonStyle::primary("添加母版 FLA", palette))
                                    .clicked()
                                {
                                    self.add_fla_project_dialog();
                                }
                            }
                            CharacterSection::Sources => {
                                if ui.add(ButtonStyle::primary("添加 FLA", palette)).clicked() {
                                    self.add_fla_project_dialog();
                                }
                            }
                            CharacterSection::Products => {}
                        },
                        Some(AssetCategory::Background) => {
                            if ui
                                .add(ButtonStyle::primary("导入文件夹", palette))
                                .clicked()
                            {
                                self.add_background_folder_dialog();
                            }
                            if ui
                                .add(ButtonStyle::secondary("选择图片", palette))
                                .clicked()
                            {
                                self.add_background_files_dialog();
                            }
                        }
                        _ => {
                            ui.add_enabled_ui(!self.scanning && !self.importing, |ui| {
                                if ui.add(ButtonStyle::primary("导入帧图", palette)).clicked() {
                                    self.choose_files();
                                }
                            });
                        }
                    }
                }
                if self.scanning {
                    ui.spinner();
                    ui.label(RichText::new("正在识别分组…").color(palette.muted));
                }
            });
        });
        ui.add_space(SPACE_S);
        if self.view == MainView::Expressions {
            ui.add_space(SPACE_S);
            self.render_character_library(ui, ctx, Vec::new());
            return;
        }
        if matches!(self.category_filter, None | Some(AssetCategory::Effect)) {
            self.render_effect_scope_filters(ui);
            ui.add_space(SPACE_S);
        }
        self.render_library_filters(ui);
        ui.add_space(SPACE_M);
        if self.category_filter == Some(AssetCategory::Character) {
            let classified = self.take_matching_effects(&query);
            self.render_character_library(ui, ctx, classified);
            return;
        }
        if self.category_filter == Some(AssetCategory::Background) {
            let classified = self.take_matching_effects(&query);
            self.render_background_library(ui, ctx, classified);
            return;
        }
        if filtered_effect_count == 0 {
            ui.add_space(SPACE_2XL * 2.0);
            ui.vertical_centered(|ui| {
                let (title, description) = match self.category_filter {
                    Some(AssetCategory::Effect) => (
                        "这里还没有特效",
                        "把一个文件夹或一批序列帧拖进窗口，SequenceFX 会自动识别分组。",
                    ),
                    Some(AssetCategory::Character) => (
                        "还没有角色动作素材",
                        "导入动作帧后可在这里标记为静态或动态动作；FLA 人物元件索引将在实际样本接入后启用。",
                    ),
                    Some(AssetCategory::Background) => (
                        "还没有背景素材",
                        "导入背景图片后，在素材详情的“素材分类”中标记为具体场景或季节。",
                    ),
                    None => (
                        "素材库还是空的",
                        "导入帧图后可在详情中把素材归类为特效、角色动作或背景。",
                    ),
                };
                ui.label(
                    RichText::new(title)
                        .font(FontId::new(19.0, FontKind::Strong.family())),
                );
                ui.add_space(SPACE_S);
                ui.label(
                    RichText::new(description).color(palette.muted),
                );
                ui.add_space(SPACE_L);
                if ui
                    .add(ButtonStyle::primary("选择帧文件", palette))
                    .clicked()
                {
                    self.choose_files();
                }
            });
            return;
        }
        let all_effects = std::mem::take(&mut self.effects);
        let effects = all_effects
            .iter()
            .filter(|effect| self.effect_matches(effect, &query))
            .collect::<Vec<_>>();
        let mut open_effect: Option<i64> = None;
        ScrollArea::vertical()
            .id_salt("library_grid_scroll")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                let available = ui.available_width();
                let gap = 12.0;
                let (columns, card_width) = responsive_grid(available, 220.0, gap);
                for row in effects.chunks(columns) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for effect in row {
                            let thumbnail = self.thumbnails.get(&effect.id);
                            if effect_card(
                                ui,
                                effect,
                                thumbnail,
                                palette,
                                card_width,
                                stage_background,
                            )
                            .clicked()
                            {
                                open_effect = Some(effect.id);
                            }
                        }
                    });
                    ui.add_space(gap);
                }
            });
        drop(effects);
        self.effects = all_effects;
        if let Some(id) = open_effect {
            self.open_detail(id, ctx);
        }
    }

    fn take_matching_effects(&mut self, query: &str) -> Vec<Effect> {
        let all = std::mem::take(&mut self.effects);
        let (matching, remaining): (Vec<Effect>, Vec<Effect>) = all
            .into_iter()
            .partition(|effect| self.effect_matches(effect, query));
        self.effects = remaining;
        matching
    }

    fn render_library_filters(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette;
        match self.category_filter {
            Some(AssetCategory::Character) => {
                glass_frame(palette, 16, Margin::same(4), GlassKind::Control).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for (section, label) in [
                            (CharacterSection::Products, "成品角色"),
                            (CharacterSection::Templates, "合成母版"),
                            (CharacterSection::Sources, "角色原料"),
                        ] {
                            if segment_tab(ui, label, self.character_section == section, palette)
                                && self.character_section != section
                            {
                                self.character_section = section;
                            }
                        }
                    });
                });
                ui.add_space(SPACE_M);
                if self.character_section == CharacterSection::Products {
                    ui.horizontal(|ui| {
                        if filter_pill(ui, "全部角色", self.character_filter.is_none(), palette)
                        {
                            self.character_filter = None;
                        }
                        if filter_pill(
                            ui,
                            "静态成品",
                            self.character_filter.as_deref() == Some("static_action"),
                            palette,
                        ) {
                            self.character_filter = Some("static_action".into());
                        }
                        if filter_pill(
                            ui,
                            "动态成品",
                            self.character_filter.as_deref() == Some("dynamic_action"),
                            palette,
                        ) {
                            self.character_filter = Some("dynamic_action".into());
                        }
                    });
                }
            }
            Some(AssetCategory::Background) => {
                ui.horizontal(|ui| {
                    if filter_pill(ui, "全部背景", self.background_filter.is_none(), palette) {
                        self.background_filter = None;
                        self.season_filter = None;
                    }
                    if filter_pill(
                        ui,
                        "具体场景",
                        self.background_filter.as_deref() == Some("scene"),
                        palette,
                    ) {
                        self.background_filter = Some("scene".into());
                        self.season_filter = None;
                    }
                    if filter_pill(
                        ui,
                        "季节",
                        self.background_filter.as_deref() == Some("season"),
                        palette,
                    ) {
                        self.background_filter = Some("season".into());
                        self.season_filter = None;
                    }
                });
                if self.background_filter.as_deref() == Some("season") {
                    ui.add_space(SPACE_S);
                    ui.horizontal(|ui| {
                        if filter_pill(ui, "全部季节", self.season_filter.is_none(), palette) {
                            self.season_filter = None;
                        }
                        for season in ["春", "夏", "秋", "冬"] {
                            if filter_pill(
                                ui,
                                season,
                                self.season_filter.as_deref() == Some(season),
                                palette,
                            ) {
                                self.season_filter = Some(season.into());
                            }
                        }
                    });
                }
            }
            Some(AssetCategory::Effect) | None => {}
        }
    }

    fn render_effect_scope_filters(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette;
        let tags = self.all_tags();
        ScrollArea::horizontal()
            .id_salt("effect_scope_filters")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = SPACE_S;
                    if filter_pill(
                        ui,
                        "全部特效",
                        self.active_tag.is_none() && !self.favorites_only,
                        palette,
                    ) {
                        self.active_tag = None;
                        self.favorites_only = false;
                    }
                    if filter_pill(ui, "收藏", self.favorites_only, palette) {
                        self.active_tag = None;
                        self.favorites_only = true;
                    }
                    for (tag, count) in tags {
                        if filter_pill(
                            ui,
                            &format!("{tag}  {count}"),
                            self.active_tag.as_ref() == Some(&tag),
                            palette,
                        ) {
                            self.favorites_only = false;
                            self.active_tag = Some(tag);
                        }
                    }
                });
            });
    }

    fn render_detail(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        let Some(effect) = self.detail_effect.clone() else {
            self.view = MainView::Library;
            return;
        };
        let palette = self.palette;
        ui.horizontal(|ui| {
            if ui.add(ButtonStyle::secondary("返回", palette)).clicked() {
                self.close_detail();
            }
            ui.add_space(SPACE_S);
            ui.label(
                RichText::new(&effect.name)
                    .font(FontId::new(24.0, FontKind::Strong.family()))
                    .color(palette.text),
            );
            ui.label(
                RichText::new(format!(
                    "{} 帧 · {} fps",
                    effect.frame_count,
                    format_fps(effect.fps)
                ))
                .color(palette.muted),
            );
        });
        ui.add_space(SPACE_M);

        let width = ui.available_width();
        if width >= 920.0 {
            ui.horizontal_top(|ui| {
                let preview_width = width - 340.0;
                ui.allocate_ui_with_layout(
                    egui::vec2(preview_width, ui.available_height()),
                    Layout::top_down(Align::Min),
                    |ui| self.render_preview(ui, ctx, &effect),
                );
                ui.add_space(SPACE_L);
                ui.allocate_ui_with_layout(
                    egui::vec2(324.0, ui.available_height()),
                    Layout::top_down(Align::Min),
                    |ui| self.render_detail_meta(ui, &effect),
                );
            });
        } else {
            ScrollArea::vertical()
                .id_salt("narrow_detail")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    self.render_preview(ui, ctx, &effect);
                    ui.add_space(SPACE_L);
                    self.render_detail_meta(ui, &effect);
                });
        }
    }

    fn render_preview(&mut self, ui: &mut egui::Ui, ctx: &Context, effect: &Effect) {
        self.request_preview_window(ctx);
        let palette = self.palette;
        let fallback_background = self.settings.default_stage_background;
        glass_frame(palette, 20, Margin::same(14), GlassKind::Card).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let stage_height = (ui.available_height() - 98.0).clamp(280.0, 590.0);
            let (stage, response) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), stage_height),
                Sense::click_and_drag(),
            );
            let painter = ui.painter_at(stage);
            let stage_background = self
                .preview
                .as_ref()
                .map(|preview| preview.stage_background)
                .unwrap_or(fallback_background);
            paint_stage_backdrop(&painter, stage, 8.0, stage_background, palette);
            if let Some(preview) = self.preview.as_mut() {
                if response.dragged() {
                    preview.pan += response.drag_delta();
                }
                if response.hovered() {
                    let scroll = ui.input(|input| input.smooth_scroll_delta.y);
                    if scroll.abs() > 0.0 {
                        preview.zoom = (preview.zoom * (1.0 + scroll * 0.0015)).clamp(0.1, 8.0);
                    }
                }
                let canvas_aspect = effect.width.max(1) as f32 / effect.height.max(1) as f32;
                let canvas_size = fit_aspect(canvas_aspect, stage.size() * 0.88) * preview.zoom;
                let canvas_rect =
                    egui::Rect::from_center_size(stage.center() + preview.pan, canvas_size);
                let overlay_text = if stage_background == StageBackground::Light {
                    Color32::from_rgb(46, 52, 62)
                } else {
                    Color32::from_white_alpha(210)
                };
                if let Some(texture) = preview.textures.get(&preview.current) {
                    let base = texture.size_vec2();
                    let scale = fit_scale(base, canvas_rect.size());
                    let image_rect =
                        egui::Rect::from_center_size(canvas_rect.center(), base * scale);
                    painter.image(
                        texture.id(),
                        image_rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                } else {
                    painter.text(
                        canvas_rect.center(),
                        Align2::CENTER_CENTER,
                        "正在准备预览…",
                        FontId::proportional(14.0),
                        overlay_text,
                    );
                }
                painter.text(
                    stage.left_bottom() + Vec2::new(12.0, -10.0),
                    Align2::LEFT_BOTTOM,
                    format!("第 {} / {} 帧", preview.current + 1, preview.length()),
                    FontId::proportional(12.0),
                    overlay_text,
                );
            }
            ui.add_space(SPACE_M);
            if let Some(preview) = self.preview.as_mut() {
                let length = preview.length();
                ui.horizontal(|ui| {
                    if button_compact(
                        ui,
                        if preview.playing { "暂停" } else { "播放" },
                        palette,
                        true,
                    )
                    .clicked()
                    {
                        preview.playing = !preview.playing;
                        preview.elapsed = 0.0;
                    }
                    if button_compact(ui, "上一帧", palette, false).clicked() {
                        preview.playing = false;
                        preview.step(-1);
                    }
                    if button_compact(ui, "下一帧", palette, false).clicked() {
                        preview.playing = false;
                        preview.step(1);
                    }
                    ui.checkbox(&mut preview.looping, "循环");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{:.0}%", preview.zoom * 100.0))
                                .color(palette.muted)
                                .size(12.0),
                        );
                        ComboBox::from_id_salt("stage_background")
                            .selected_text(match preview.stage_background {
                                StageBackground::Checker => "棋盘格",
                                StageBackground::Dark => "深色背景",
                                StageBackground::Light => "浅色背景",
                            })
                            .width(104.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut preview.stage_background,
                                    StageBackground::Checker,
                                    "棋盘格",
                                );
                                ui.selectable_value(
                                    &mut preview.stage_background,
                                    StageBackground::Dark,
                                    "深色背景",
                                );
                                ui.selectable_value(
                                    &mut preview.stage_background,
                                    StageBackground::Light,
                                    "浅色背景",
                                );
                            });
                    });
                });
                ui.add_space(SPACE_XS);
                let mut frame = preview.current;
                let changed = ui
                    .add(
                        egui::Slider::new(&mut frame, 0..=length.saturating_sub(1))
                            .show_value(false),
                    )
                    .changed();
                if changed {
                    preview.playing = false;
                    preview.move_to(frame);
                }
            }
        });
    }

    fn render_detail_meta(&mut self, ui: &mut egui::Ui, effect: &Effect) {
        let palette = self.palette;
        let Some(mut form) = self.detail_form.take() else {
            return;
        };
        let mut save = false;
        let mut toggle_favorite = false;
        let mut export = false;
        let mut trash = false;
        ScrollArea::vertical()
            .id_salt("detail_meta_scroll")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                glass_frame(palette, 20, Margin::same(18), GlassKind::Card)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("素材信息")
                                .font(FontId::new(16.0, FontKind::Strong.family())),
                        );
                        ui.add_space(SPACE_M);
                        field_label(ui, "名称", palette);
                        ui.add(TextEdit::singleline(&mut form.name).desired_width(f32::INFINITY));
                        ui.add_space(SPACE_M);
                        field_label(ui, "素材分类", palette);
                        let previous_category = form.category;
                        ComboBox::from_id_salt("asset_category")
                            .selected_text(category_label(form.category))
                            .width(ui.available_width())
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut form.category,
                                    AssetCategory::Effect,
                                    "特效",
                                );
                                ui.selectable_value(
                                    &mut form.category,
                                    AssetCategory::Character,
                                    "角色",
                                );
                                ui.selectable_value(
                                    &mut form.category,
                                    AssetCategory::Background,
                                    "背景",
                                );
                            });
                        if form.category != previous_category {
                            form.subtype = default_subtype(form.category).to_string();
                            form.group_name.clear();
                        }
                        match form.category {
                            AssetCategory::Effect => {}
                            AssetCategory::Character => {
                                ui.add_space(SPACE_M);
                                ui.horizontal_top(|ui| {
                                    ui.vertical(|ui| {
                                        field_label(ui, "动作类型", palette);
                                        ComboBox::from_id_salt("character_subtype")
                                            .selected_text(character_subtype_label(
                                                &form.subtype,
                                            ))
                                            .width(124.0)
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut form.subtype,
                                                    "static_action".into(),
                                                    "静态动作",
                                                );
                                                ui.selectable_value(
                                                    &mut form.subtype,
                                                    "dynamic_action".into(),
                                                    "动态动作",
                                                );
                                            });
                                    });
                                    ui.add_space(SPACE_M);
                                    ui.vertical(|ui| {
                                        field_label(ui, "动作名称（可选）", palette);
                                        ui.add(
                                            TextEdit::singleline(&mut form.group_name)
                                                .hint_text("例如：待机、奔跑")
                                                .desired_width(150.0),
                                        );
                                    });
                                });
                            }
                            AssetCategory::Background => {
                                ui.add_space(SPACE_M);
                                let previous_subtype = form.subtype.clone();
                                ui.horizontal_top(|ui| {
                                    ui.vertical(|ui| {
                                        field_label(ui, "背景类型", palette);
                                        ComboBox::from_id_salt("background_subtype")
                                            .selected_text(if form.subtype == "season" {
                                                "季节"
                                            } else {
                                                "具体场景"
                                            })
                                            .width(124.0)
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut form.subtype,
                                                    "scene".into(),
                                                    "具体场景",
                                                );
                                                ui.selectable_value(
                                                    &mut form.subtype,
                                                    "season".into(),
                                                    "季节",
                                                );
                                            });
                                    });
                                    ui.add_space(SPACE_M);
                                    ui.vertical(|ui| {
                                        if form.subtype == "season" {
                                            field_label(ui, "季节", palette);
                                            if previous_subtype != "season"
                                                && !matches!(
                                                    form.group_name.as_str(),
                                                    "春" | "夏" | "秋" | "冬"
                                                )
                                            {
                                                form.group_name = "春".into();
                                            }
                                            ComboBox::from_id_salt("background_season")
                                                .selected_text(if form.group_name.is_empty() {
                                                    "选择季节"
                                                } else {
                                                    &form.group_name
                                                })
                                                .width(124.0)
                                                .show_ui(ui, |ui| {
                                                    for season in ["春", "夏", "秋", "冬"] {
                                                        ui.selectable_value(
                                                            &mut form.group_name,
                                                            season.into(),
                                                            season,
                                                        );
                                                    }
                                                });
                                        } else {
                                            field_label(ui, "具体场景", palette);
                                            ui.add(
                                                TextEdit::singleline(&mut form.group_name)
                                                    .hint_text("例如：森林、城镇")
                                                    .desired_width(150.0),
                                            );
                                        }
                                    });
                                });
                            }
                        }
                        ui.add_space(SPACE_M);
                        ui.horizontal_top(|ui| {
                            ui.vertical(|ui| {
                                field_label(ui, "预览帧率", palette);
                                ui.add(
                                    DragValue::new(&mut form.fps)
                                        .range(1.0..=240.0)
                                        .speed(1.0)
                                        .suffix(" fps")
                                        .fixed_decimals(1),
                                );
                            });
                            ui.add_space(SPACE_M);
                            ui.vertical(|ui| {
                                field_label(ui, "画布", palette);
                                ui.add_space(6.0);
                                ui.allocate_ui_with_layout(
                                    Vec2::new(132.0, 24.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "{} × {} px",
                                                effect.width, effect.height
                                            ))
                                            .color(palette.text),
                                        );
                                    },
                                );
                            });
                        });
                        ui.add_space(SPACE_M);
                        field_label(ui, "标签", palette);
                        ui.add(
                            TextEdit::singleline(&mut form.tags)
                                .hint_text("用逗号分隔，例如：火焰，待机")
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(SPACE_M);
                        field_label(ui, "备注", palette);
                        ui.add(
                            TextEdit::multiline(&mut form.notes)
                                .desired_rows(4)
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(SPACE_L);
                        ui.horizontal(|ui| {
                            if ui.add(ButtonStyle::primary("保存信息", palette)).clicked() {
                                save = true;
                            }
                            let favorite = if effect.favorite {
                                "取消收藏"
                            } else {
                                "收藏"
                            };
                            if ui.add(ButtonStyle::secondary(favorite, palette)).clicked() {
                                toggle_favorite = true;
                            }
                        });
                    });
                ui.add_space(SPACE_M);
                glass_frame(palette, 20, Margin::same(18), GlassKind::Card)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("复用与文件")
                                .font(FontId::new(16.0, FontKind::Strong.family())),
                        );
                        ui.add_space(SPACE_S);
                        ui.label(
                            RichText::new(
                                "Animate 面板首次单击加载后可直接拖入当前图层帧；其他软件请导出标准序列包。",
                            )
                            .color(palette.muted)
                            .size(12.0),
                        );
                        ui.add_space(SPACE_M);
                        ui.horizontal(|ui| {
                            ui.add_enabled_ui(!self.exporting, |ui| {
                                if ui
                                    .add(ButtonStyle::primary(
                                        if self.exporting {
                                            "正在导出…"
                                        } else {
                                            "导出序列包"
                                        },
                                        palette,
                                    ))
                                    .clicked()
                                {
                                    export = true;
                                }
                            });
                            if ui.add(ButtonStyle::danger("移到回收站", palette)).clicked() {
                                trash = true;
                            }
                        });
                        ui.add_space(SPACE_M);
                        ui.label(
                            RichText::new(format!(
                                "{} · {} 帧 · {:.1} KB",
                                effect.format.to_uppercase(),
                                effect.frame_count,
                                effect.frames.iter().map(|f| f.byte_size).sum::<u64>() as f32
                                    / 1024.0
                            ))
                            .color(palette.muted)
                            .size(12.0),
                        );
                    });
            });
        self.detail_form = Some(form);
        if save {
            self.save_detail();
        }
        if toggle_favorite {
            self.toggle_favorite();
        }
        if export {
            self.export_current();
        }
        if trash {
            self.move_current_to_trash();
        }
    }

    fn all_trash_items(&self) -> Vec<TrashItem> {
        let mut items = Vec::new();
        items.extend(self.trash.iter().map(|effect| TrashItem {
            kind: TrashItemKind::Effect,
            id: effect.id,
        }));
        items.extend(self.trashed_fla_projects.iter().map(|project| TrashItem {
            kind: TrashItemKind::FlaProject,
            id: project.id,
        }));
        items.extend(
            self.trashed_character_variants
                .iter()
                .map(|variant| TrashItem {
                    kind: TrashItemKind::CharacterVariant,
                    id: variant.id,
                }),
        );
        items.extend(self.trashed_backgrounds.iter().map(|asset| TrashItem {
            kind: TrashItemKind::Background,
            id: asset.id,
        }));
        items.extend(self.trashed_expression_packs.iter().map(|pack| TrashItem {
            kind: TrashItemKind::ExpressionPack,
            id: pack.id,
        }));
        items
    }

    fn trash_item_label(&self, item: TrashItem) -> String {
        match item.kind {
            TrashItemKind::Effect => self
                .trash
                .iter()
                .find(|effect| effect.id == item.id)
                .map(|effect| format!("特效 · {}", effect.name)),
            TrashItemKind::FlaProject => self
                .trashed_fla_projects
                .iter()
                .find(|project| project.id == item.id)
                .map(|project| format!("角色项目 · {}", project.character_name)),
            TrashItemKind::CharacterVariant => self
                .trashed_character_variants
                .iter()
                .find(|variant| variant.id == item.id)
                .map(|variant| format!("成品角色 · {}", variant.name)),
            TrashItemKind::Background => self
                .trashed_backgrounds
                .iter()
                .find(|asset| asset.id == item.id)
                .map(|asset| format!("背景 · {}", asset.name)),
            TrashItemKind::ExpressionPack => self
                .trashed_expression_packs
                .iter()
                .find(|pack| pack.id == item.id)
                .map(|pack| format!("表情包 · {}", pack.name)),
        }
        .unwrap_or_else(|| "已删除素材".into())
    }

    fn purge_trash_items(&mut self, items: &[TrashItem]) {
        let Some(library) = self.library.clone() else {
            return;
        };
        let mut removed = 0usize;
        let mut errors = Vec::new();
        let effect_ids = items
            .iter()
            .filter(|item| item.kind == TrashItemKind::Effect)
            .map(|item| item.id)
            .collect::<Vec<_>>();
        if !effect_ids.is_empty() {
            match library.purge_effects(&effect_ids) {
                Ok(count) => removed += count,
                Err(error) => errors.push(error.to_string()),
            }
        }
        for item in items
            .iter()
            .filter(|item| item.kind != TrashItemKind::Effect)
        {
            let result = match item.kind {
                TrashItemKind::Effect => continue,
                TrashItemKind::FlaProject => library.purge_fla_project(item.id),
                TrashItemKind::CharacterVariant => library.purge_character_variant(item.id),
                TrashItemKind::Background => library.purge_background(item.id),
                TrashItemKind::ExpressionPack => library.purge_expression_pack(item.id),
            };
            match result {
                Ok(()) => removed += 1,
                Err(error) => errors.push(error.to_string()),
            }
        }
        self.trash_selection.clear();
        self.refresh();
        if errors.is_empty() {
            self.notify(
                format!("已彻底清理 {removed} 项。源 FLA、背景原图不会被删除。"),
                false,
            );
        } else {
            self.notify(
                format!(
                    "已彻底清理 {removed} 项，另有 {} 项失败：{}",
                    errors.len(),
                    errors.join("；")
                ),
                true,
            );
        }
    }

    fn render_trash(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette;
        let current_items = self.all_trash_items();
        self.trash_selection
            .retain(|item| current_items.contains(item));
        let selected_items = current_items
            .iter()
            .copied()
            .filter(|item| self.trash_selection.contains(item))
            .collect::<Vec<_>>();
        let total = current_items.len();
        let selected = selected_items.len();
        let all_selected = total > 0 && selected == total;
        let mut toggle_all = false;
        let mut confirm_request: Option<Vec<TrashItem>> = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new("回收站").font(FontId::new(24.0, FontKind::Strong.family())));
            ui.label(RichText::new(format!("{total} 项")).color(palette.muted));
            if selected > 0 {
                ui.label(
                    RichText::new(format!("已选 {selected} 项"))
                        .color(palette.warning)
                        .size(12.0),
                );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(total > 0, ButtonStyle::secondary("清空回收站", palette))
                    .on_hover_text("确认后彻底删除回收站中的全部内容")
                    .clicked()
                {
                    confirm_request = Some(current_items.clone());
                }
                if ui
                    .add_enabled(
                        selected > 0,
                        ButtonStyle::danger(
                            &if selected > 0 {
                                format!("彻底删除所选（{selected}）")
                            } else {
                                "彻底删除所选".into()
                            },
                            palette,
                        ),
                    )
                    .clicked()
                {
                    confirm_request = Some(selected_items.clone());
                }
                if total > 0 {
                    if ui
                        .add(ButtonStyle::secondary(
                            if all_selected {
                                "取消全选"
                            } else {
                                "全选"
                            },
                            palette,
                        ))
                        .clicked()
                    {
                        toggle_all = true;
                    }
                }
            });
        });
        if toggle_all {
            if all_selected {
                self.trash_selection.clear();
            } else {
                self.trash_selection.extend(current_items.iter().copied());
            }
        }
        if let Some(items) = confirm_request {
            self.confirm_purge = Some(items);
        }
        ui.add_space(SPACE_M);
        if total == 0 {
            ui.add_space(88.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("回收站里还没有内容")
                        .font(FontId::new(18.0, FontKind::Strong.family())),
                );
                ui.add_space(SPACE_S);
                ui.label(
                    RichText::new("从素材库移到回收站的特效、角色项目、成品角色、表情包和背景索引会暂存在这里。")
                        .color(palette.muted),
                );
                ui.add_space(SPACE_XS);
                ui.label(
                    RichText::new("可以恢复原素材，也可以勾选后批量彻底删除；源 FLA 和背景原图不会被删除。")
                        .color(palette.faint)
                        .size(12.0),
                );
            });
            return;
        }
        ScrollArea::vertical()
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                let trash = self.trash.clone();
                for effect in trash {
                    let item = TrashItem {
                        kind: TrashItemKind::Effect,
                        id: effect.id,
                    };
                    Frame::new()
                        .fill(palette.panel)
                        .corner_radius(10)
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let mut selected = self.trash_selection.contains(&item);
                                if ui
                                    .checkbox(&mut selected, "")
                                    .on_hover_text("选择用于批量彻底删除")
                                    .changed()
                                {
                                    if selected {
                                        self.trash_selection.insert(item);
                                    } else {
                                        self.trash_selection.remove(&item);
                                    }
                                }
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(&effect.name)
                                            .font(FontId::new(15.0, FontKind::Strong.family())),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "{} 帧 · {} × {} · {} fps",
                                            effect.frame_count,
                                            effect.width,
                                            effect.height,
                                            format_fps(effect.fps)
                                        ))
                                        .color(palette.muted)
                                        .size(12.0),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(ButtonStyle::secondary("恢复", palette)).clicked() {
                                        if let Some(library) = &self.library {
                                            match library.restore_from_trash(effect.id) {
                                                Ok(()) => {
                                                    self.trash_selection.remove(&item);
                                                    self.refresh();
                                                    self.notify("特效已恢复。", false);
                                                }
                                                Err(error) => self.notify(error.to_string(), true),
                                            }
                                        }
                                    }
                                });
                            });
                        });
                    ui.add_space(SPACE_S);
                }
                for project in self.trashed_fla_projects.clone() {
                    let item = TrashItem {
                        kind: TrashItemKind::FlaProject,
                        id: project.id,
                    };
                    Frame::new()
                        .fill(palette.panel)
                        .corner_radius(10)
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let mut selected = self.trash_selection.contains(&item);
                                if ui
                                    .checkbox(&mut selected, "")
                                    .on_hover_text("选择用于批量彻底删除")
                                    .changed()
                                {
                                    if selected {
                                        self.trash_selection.insert(item);
                                    } else {
                                        self.trash_selection.remove(&item);
                                    }
                                }
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "角色项目 · {}",
                                            project.character_name
                                        ))
                                        .font(FontId::new(15.0, FontKind::Strong.family())),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "{} · {} 个动作 · 源 FLA 未改动",
                                            project.name,
                                            project.actions.len()
                                        ))
                                        .color(palette.muted)
                                        .size(12.0),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(ButtonStyle::secondary("恢复", palette)).clicked() {
                                        if let Some(library) = &self.library {
                                            match library.restore_fla_project(project.id) {
                                                Ok(()) => {
                                                    self.trash_selection.remove(&item);
                                                    self.refresh();
                                                    self.notify("角色项目已恢复。", false);
                                                }
                                                Err(error) => self.notify(error.to_string(), true),
                                            }
                                        }
                                    }
                                });
                            });
                        });
                    ui.add_space(SPACE_S);
                }
                for variant in self.trashed_character_variants.clone() {
                    let item = TrashItem {
                        kind: TrashItemKind::CharacterVariant,
                        id: variant.id,
                    };
                    Frame::new()
                        .fill(palette.panel)
                        .corner_radius(10)
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let mut selected = self.trash_selection.contains(&item);
                                if ui
                                    .checkbox(&mut selected, "")
                                    .on_hover_text("选择用于批量彻底删除")
                                    .changed()
                                {
                                    if selected {
                                        self.trash_selection.insert(item);
                                    } else {
                                        self.trash_selection.remove(&item);
                                    }
                                }
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(format!("成品角色 · {}", variant.name))
                                            .font(FontId::new(15.0, FontKind::Strong.family())),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "{} 帧 · {}",
                                            variant.frame_count, variant.symbol_name
                                        ))
                                        .color(palette.muted)
                                        .size(12.0),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(ButtonStyle::secondary("恢复", palette)).clicked() {
                                        if let Some(library) = &self.library {
                                            match library.restore_character_variant(variant.id) {
                                                Ok(()) => {
                                                    self.trash_selection.remove(&item);
                                                    self.refresh();
                                                    self.notify("成品角色已恢复。", false);
                                                }
                                                Err(error) => self.notify(error.to_string(), true),
                                            }
                                        }
                                    }
                                });
                            });
                        });
                    ui.add_space(SPACE_S);
                }
                for asset in self.trashed_backgrounds.clone() {
                    let item = TrashItem {
                        kind: TrashItemKind::Background,
                        id: asset.id,
                    };
                    Frame::new()
                        .fill(palette.panel)
                        .corner_radius(10)
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let mut selected = self.trash_selection.contains(&item);
                                if ui
                                    .checkbox(&mut selected, "")
                                    .on_hover_text("选择用于批量彻底删除")
                                    .changed()
                                {
                                    if selected {
                                        self.trash_selection.insert(item);
                                    } else {
                                        self.trash_selection.remove(&item);
                                    }
                                }
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(format!("背景 · {}", asset.name))
                                            .font(FontId::new(15.0, FontKind::Strong.family())),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "{} · 原图仍位于 {}",
                                            asset.group_name,
                                            asset.path.display()
                                        ))
                                        .color(palette.muted)
                                        .size(12.0),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(ButtonStyle::secondary("恢复", palette)).clicked() {
                                        if let Some(library) = &self.library {
                                            match library.restore_background(asset.id) {
                                                Ok(()) => {
                                                    self.trash_selection.remove(&item);
                                                    self.refresh();
                                                    self.notify("背景索引已恢复。", false);
                                                }
                                                Err(error) => self.notify(error.to_string(), true),
                                            }
                                        }
                                    }
                                });
                            });
                        });
                    ui.add_space(SPACE_S);
                }
                for pack in self.trashed_expression_packs.clone() {
                    let item = TrashItem {
                        kind: TrashItemKind::ExpressionPack,
                        id: pack.id,
                    };
                    Frame::new()
                        .fill(palette.panel)
                        .corner_radius(10)
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let mut selected = self.trash_selection.contains(&item);
                                if ui
                                    .checkbox(&mut selected, "")
                                    .on_hover_text("选择用于批量彻底删除")
                                    .changed()
                                {
                                    if selected {
                                        self.trash_selection.insert(item);
                                    } else {
                                        self.trash_selection.remove(&item);
                                    }
                                }
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(format!("表情包 · {}", pack.name))
                                            .font(FontId::new(15.0, FontKind::Strong.family())),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "{} 个图形元件 · 源 FLA 未改动",
                                            pack.items.len()
                                        ))
                                        .color(palette.muted)
                                        .size(12.0),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(ButtonStyle::secondary("恢复", palette)).clicked() {
                                        if let Some(library) = &self.library {
                                            match library.restore_expression_pack(pack.id) {
                                                Ok(()) => {
                                                    self.trash_selection.remove(&item);
                                                    self.refresh();
                                                    self.notify("表情包已恢复。", false);
                                                }
                                                Err(error) => self.notify(error.to_string(), true),
                                            }
                                        }
                                    }
                                });
                            });
                        });
                    ui.add_space(SPACE_S);
                }
            });
    }

    fn render_empty_library(&mut self, ctx: &Context) {
        let palette = self.palette;
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(Color32::TRANSPARENT)
                    .inner_margin(Margin {
                        left: 16,
                        right: 16,
                        top: 0,
                        bottom: 16,
                    }),
            )
            .show(ctx, |ui| {
                let rect = ui.available_rect_before_wrap();
                if rect.width() < 2.0 || rect.height() < 2.0 {
                    return;
                }
                paint_glass_panel(
                    ui.painter(),
                    rect,
                    26.0,
                    palette,
                    palette.canvas_glass,
                    28.0,
                );
                let inner = rect.shrink(24.0);
                let mut content_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(inner)
                        .layout(Layout::top_down(Align::Min)),
                );
                content_ui.set_clip_rect(inner);
                content_ui.vertical_centered(|ui| {
                    ui.add_space((inner.height() * 0.36).max(72.0));
                    ui.label(
                        RichText::new("选择一个素材库目录")
                            .font(FontId::new(28.0, FontKind::Strong.family()))
                            .color(palette.text),
                    );
                    ui.add_space(SPACE_S);
                    ui.label(
                        RichText::new(
                            "目录里会保存索引、原帧和可重建缓存；关闭程序后可整体移动或复制。",
                        )
                        .color(palette.muted),
                    );
                    ui.add_space(SPACE_XL);
                    if ui
                        .add(ButtonStyle::primary("选择或创建目录", palette))
                        .clicked()
                    {
                        self.choose_library();
                    }
                });
                let _ = ui.allocate_rect(rect, Sense::hover());
            });
    }

    fn render_settings(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        let palette = self.palette;
        if self.settings_usage.is_none() && !self.settings_usage_failed {
            if let Some(result) = self.library.as_ref().map(Library::storage_usage) {
                match result {
                    Ok(usage) => self.settings_usage = Some(usage),
                    Err(_) => self.settings_usage_failed = true,
                }
            }
        }

        let mut reset_preferences = false;
        let mut theme_choice: Option<ThemeKind> = None;
        let mut preferences_changed = false;
        let mut choose_library = false;
        let mut reveal_path: Option<PathBuf> = None;
        let mut refresh_usage = false;
        let mut clear_cache = false;
        let mut copy_text: Option<String> = None;
        let mut choose_animate_path = false;
        let mut launch_animate_now = false;
        if !self.animate_path_checked {
            self.detected_animate_path =
                animate::find_executable(self.settings.animate_path.as_deref());
            self.animate_path_checked = true;
        }
        let animate_executable = self.detected_animate_path.clone();
        let animate_configured = self.settings.animate_path.is_some();

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("设置")
                    .font(FontId::new(24.0, FontKind::Strong.family()))
                    .color(palette.text),
            );
            ui.label(
                RichText::new("主题、动效、预览默认值与素材库管理")
                    .color(palette.muted)
                    .size(12.0),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(ButtonStyle::secondary("恢复默认设置", palette))
                    .on_hover_text("恢复默认主题、动效与预览设置，保留当前素材库")
                    .clicked()
                {
                    reset_preferences = true;
                }
            });
        });
        ui.add_space(SPACE_M);

        let library_root = self
            .library
            .as_ref()
            .map(|library| library.root().to_path_buf());
        let usage = self.settings_usage;
        let usage_failed = self.settings_usage_failed;

        ScrollArea::vertical()
            .id_salt("settings_scroll")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                            glass_frame(palette, 20, Margin::same(18), GlassKind::Card).show(
                                ui,
                                |ui| {
                                    ui.set_width(ui.available_width());
                                    settings_section_header(
                                        ui,
                                        "外观与动效",
                                        "切换界面主题，并控制导航、卡片与提示动效。",
                                        palette,
                                    );
                                    ui.add_space(SPACE_M);
                                    let gap = SPACE_M;
                                    let available = ui.available_width();
                                    let columns: usize = if available >= 520.0 {
                                        ThemeKind::ALL.len()
                                    } else {
                                        1
                                    };
                                    let card_width = ((available
                                        - gap * (columns.saturating_sub(1) as f32))
                                        / columns as f32)
                                        .floor()
                                        .max(160.0);
                                    for row in ThemeKind::ALL.chunks(columns) {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = gap;
                                            for theme in row {
                                                if theme_card(
                                                    ui,
                                                    *theme,
                                                    self.settings.theme == *theme,
                                                    palette,
                                                    card_width,
                                                )
                                                .clicked()
                                                {
                                                    theme_choice = Some(*theme);
                                                }
                                            }
                                        });
                                        ui.add_space(SPACE_S);
                                    }
                                    ui.add_space(SPACE_XS);
                                    if setting_toggle_row(
                                        ui,
                                        palette,
                                        "settings-animations",
                                        "启用界面动效",
                                        "导航指示条、角色转台、卡片悬停与提示淡入淡出；页面内容即时切换，不整页滑动",
                                        &mut self.settings.animations,
                                    ) {
                                        preferences_changed = true;
                                    }
                                    ui.add_space(SPACE_S);
                                    let animations_enabled = self.settings.animations;
                                    let mut scale = self.settings.animation_scale;
                                    ui.horizontal(|ui| {
                                        ui.set_width(ui.available_width());
                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 1.0;
                                            ui.label(
                                                RichText::new("动效时长")
                                                    .color(if animations_enabled {
                                                        palette.text
                                                    } else {
                                                        palette.faint
                                                    })
                                                    .size(13.0),
                                            );
                                            ui.label(
                                                RichText::new("越小越干脆，越大越舒缓")
                                                    .color(palette.muted)
                                                    .size(11.0),
                                            );
                                        });
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(format!("×{scale:.2}"))
                                                        .color(if animations_enabled {
                                                            palette.accent
                                                        } else {
                                                            palette.faint
                                                        })
                                                        .size(12.0),
                                                );
                                                ui.add_enabled_ui(animations_enabled, |ui| {
                                                    ui.add(
                                                        egui::Slider::new(
                                                            &mut scale,
                                                            0.5..=1.5,
                                                        )
                                                        .step_by(0.05)
                                                        .show_value(false),
                                                    );
                                                });
                                            },
                                        );
                                    });
                                    if (scale - self.settings.animation_scale).abs() > f32::EPSILON {
                                        self.settings.animation_scale = scale.clamp(0.5, 1.5);
                                        preferences_changed = true;
                                    }
                                },
                            );

                            ui.add_space(SPACE_M);
                            glass_frame(palette, 20, Margin::same(18), GlassKind::Card).show(
                                ui,
                                |ui| {
                                    ui.set_width(ui.available_width());
                                    settings_section_header(
                                        ui,
                                        "预览与播放",
                                        "新建导入与打开详情时采用的默认预览行为。",
                                        palette,
                                    );
                                    ui.add_space(SPACE_M);
                                    let fps_changed = setting_control_row(
                                        ui,
                                        palette,
                                        "默认导入帧率",
                                        "扫描新素材后预填到导入检查页，可在确认前逐组修改",
                                        |ui| {
                                            ui.add(
                                                DragValue::new(
                                                    &mut self.settings.default_import_fps,
                                                )
                                                .range(1.0..=240.0)
                                                .speed(1.0)
                                                .suffix(" fps"),
                                            )
                                            .changed()
                                        },
                                    );
                                    if fps_changed {
                                        self.settings.default_import_fps =
                                            self.settings.default_import_fps.clamp(1.0, 240.0);
                                        preferences_changed = true;
                                    }
                                    ui.add_space(SPACE_S);
                                    if setting_toggle_row(
                                        ui,
                                        palette,
                                        "settings-default-loop",
                                        "默认循环播放",
                                        "打开特效详情时预览默认循环播放",
                                        &mut self.settings.default_loop,
                                    ) {
                                        preferences_changed = true;
                                    }
                                    ui.add_space(SPACE_S);
                                    if setting_toggle_row(
                                        ui,
                                        palette,
                                        "settings-auto-play",
                                        "打开详情后自动播放",
                                        "进入特效详情页立即开始播放；关闭则停在第一帧",
                                        &mut self.settings.auto_play_preview,
                                    ) {
                                        preferences_changed = true;
                                    }
                                    ui.add_space(SPACE_S);
                                    let mut stage_changed = false;
                                    setting_control_row(
                                        ui,
                                        palette,
                                        "默认预览背景",
                                        "预览舞台与特效／表情缩略图使用的底色，预览工具条中仍可临时切换",
                                        |ui| {
                                            ComboBox::from_id_salt("settings_stage_background")
                                                .selected_text(
                                                    self.settings.default_stage_background.label(),
                                                )
                                                .width(120.0)
                                                .show_ui(ui, |ui| {
                                                    for background in StageBackground::ALL {
                                                        if ui
                                                            .selectable_value(
                                                                &mut self
                                                                    .settings
                                                                    .default_stage_background,
                                                                background,
                                                                background.label(),
                                                            )
                                                            .changed()
                                                        {
                                                            stage_changed = true;
                                                        }
                                                    }
                                                });
                                            stage_changed
                                        },
                                    );
                                    if stage_changed {
                                        preferences_changed = true;
                                    }
                                },
                            );

                            ui.add_space(SPACE_M);
                            glass_frame(palette, 20, Margin::same(18), GlassKind::Card).show(
                                ui,
                                |ui| {
                                    ui.set_width(ui.available_width());
                                    settings_section_header(
                                        ui,
                                        "素材库与存储",
                                        "当前素材库目录、磁盘占用和可重建缓存。",
                                        palette,
                                    );
                                    ui.add_space(SPACE_M);
                                    let row_width = ui.available_width();
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 2.0;
                                            ui.set_max_width((row_width - 270.0).max(160.0));
                                            field_label(ui, "当前素材库", palette);
                                            match &library_root {
                                                Some(root) => {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(
                                                                root.display().to_string(),
                                                            )
                                                            .font(FontId::new(
                                                                12.0,
                                                                FontKind::Mono.family(),
                                                            ))
                                                            .color(palette.text),
                                                        )
                                                        .wrap(),
                                                    );
                                                }
                                                None => {
                                                    ui.label(
                                                        RichText::new("尚未打开素材库")
                                                            .color(palette.faint),
                                                    );
                                                }
                                            }
                                        });
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if ui
                                                .add(ButtonStyle::secondary("更换素材库", palette))
                                                .on_hover_text("打开或创建另一个独立素材库目录")
                                                .clicked()
                                            {
                                                choose_library = true;
                                            }
                                            if let Some(root) = &library_root {
                                                if ui
                                                    .add(ButtonStyle::secondary("打开目录", palette))
                                                    .clicked()
                                                {
                                                    reveal_path = Some(root.clone());
                                                }
                                                let data_dir = root.join(".sfx");
                                                if ui
                                                    .add(ButtonStyle::secondary("数据目录", palette))
                                                    .on_hover_text(
                                                        "打开保存索引、原帧、成品代理帧与缓存的 .sfx 目录",
                                                    )
                                                    .clicked()
                                                {
                                                    reveal_path = Some(if data_dir.exists() {
                                                        data_dir
                                                    } else {
                                                        root.clone()
                                                    });
                                                }
                                            }
                                        });
                                    });
                                    ui.add_space(SPACE_M);
                                    if let Some(usage) = usage {
                                        storage_usage_bar(ui, usage, palette);
                                        ui.add_space(SPACE_S);
                                        storage_row(
                                            ui,
                                            palette,
                                            "原帧与母版",
                                            usage.blob_bytes,
                                            palette.accent,
                                        );
                                        storage_row(
                                            ui,
                                            palette,
                                            "成品 FLA 与代理帧",
                                            usage.variant_bytes,
                                            palette.success,
                                        );
                                        storage_row(
                                            ui,
                                            palette,
                                            "缩略图与缓存",
                                            usage.cache_bytes,
                                            palette.warning,
                                        );
                                        storage_row(
                                            ui,
                                            palette,
                                            "数据库索引",
                                            usage.database_bytes,
                                            palette.muted,
                                        );
                                        ui.add_space(SPACE_XS);
                                        storage_row(
                                            ui,
                                            palette,
                                            "合计",
                                            usage.total_bytes(),
                                            palette.text,
                                        );
                                    } else if usage_failed {
                                        ui.label(
                                            RichText::new("无法读取素材库存储占用。")
                                                .color(palette.danger)
                                                .size(12.0),
                                        );
                                    } else {
                                        ui.label(
                                            RichText::new("无法统计素材库存储占用。")
                                                .color(palette.muted)
                                                .size(12.0),
                                        );
                                    }
                                    ui.add_space(SPACE_M);
                                    ui.horizontal(|ui| {
                                        if ui
                                            .add(ButtonStyle::secondary("重新统计", palette))
                                            .clicked()
                                        {
                                            refresh_usage = true;
                                        }
                                        if ui
                                            .add(ButtonStyle::secondary(
                                                "清理缩略图缓存",
                                                palette,
                                            ))
                                            .on_hover_text(
                                                "删除可自动重建的缩略图与 Animate 中间缓存，不影响原帧、成品和数据库",
                                            )
                                            .clicked()
                                        {
                                            clear_cache = true;
                                        }
                                        ui.label(
                                            RichText::new("缓存会在下次浏览时按需重建")
                                                .color(palette.faint)
                                                .size(11.0),
                                        );
                                    });
                                },
                            );

                            ui.add_space(SPACE_M);
                            let now_ms = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|duration| duration.as_millis() as u64)
                                .unwrap_or(0);
                            let last_ms = last_activity_ms();
                            let animate_active =
                                last_ms > 0 && now_ms.saturating_sub(last_ms) < 20_000;
                            ctx.request_repaint_after(Duration::from_millis(1000));
                            glass_frame(palette, 20, Margin::same(18), GlassKind::Card).show(
                                ui,
                                |ui| {
                                    ui.set_width(ui.available_width());
                                    settings_section_header(
                                        ui,
                                        "Animate 联动",
                                        "桌面端通过本机命名管道接收 Adobe Animate CEP 面板的预览与合成任务。",
                                        palette,
                                    );
                                    ui.add_space(SPACE_M);
                                    ui.horizontal(|ui| {
                                        let (dot_rect, _) = ui.allocate_exact_size(
                                            Vec2::new(12.0, 18.0),
                                            Sense::hover(),
                                        );
                                        ui.painter().circle_filled(
                                            dot_rect.center(),
                                            4.0,
                                            if animate_active {
                                                palette.success
                                            } else if last_ms > 0 {
                                                palette.warning
                                            } else {
                                                palette.faint
                                            },
                                        );
                                        let status = if last_ms == 0 {
                                            "尚未收到 Animate 面板请求".to_string()
                                        } else {
                                            let seconds = now_ms.saturating_sub(last_ms) / 1000;
                                            if seconds < 3 {
                                                "刚刚收到面板请求 · 联动正常".to_string()
                                            } else if seconds < 60 {
                                                format!("{seconds} 秒前收到面板请求")
                                            } else if seconds < 3600 {
                                                format!("{} 分钟前收到面板请求", seconds / 60)
                                            } else if seconds < 86_400 {
                                                format!("{} 小时前收到面板请求", seconds / 3600)
                                            } else {
                                                format!("{} 天前收到面板请求", seconds / 86_400)
                                            }
                                        };
                                        ui.label(
                                            RichText::new(status)
                                                .color(if animate_active {
                                                    palette.text
                                                } else {
                                                    palette.muted
                                                })
                                                .size(13.0),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(r"\\.\pipe\SequenceFX.v1")
                                                        .font(FontId::new(
                                                            11.0,
                                                            FontKind::Mono.family(),
                                                        ))
                                                        .color(palette.faint),
                                                );
                                            },
                                        );
                                    });
                                    ui.add_space(SPACE_S);
                                    ui.label(
                                        RichText::new(
                                            "生成预览或成品时桌面端会自动唤起 Animate 并打开 SequenceFX 面板；面板会自动列出当前素材库并回传预览、表情与母版合成结果。若面板无法连接，请重新运行安装脚本并重启 Animate。",
                                        )
                                        .color(palette.muted)
                                        .size(12.0),
                                    );
                                    ui.add_space(SPACE_M);
                                    if setting_toggle_row(
                                        ui,
                                        palette,
                                        "settings-auto-launch-animate",
                                        "生成任务时自动唤起 Animate",
                                        "生成预览或成品入队后，若 Animate 未运行会自动启动并打开 SequenceFX 面板",
                                        &mut self.settings.auto_launch_animate,
                                    ) {
                                        preferences_changed = true;
                                    }
                                    ui.add_space(SPACE_S);
                                    let animate_row_width = ui.available_width();
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 2.0;
                                            ui.set_max_width((animate_row_width - 300.0).max(160.0));
                                            field_label(ui, "Animate 程序", palette);
                                            match &animate_executable {
                                                Some(path) => {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(path.display().to_string())
                                                                .font(FontId::new(
                                                                    12.0,
                                                                    FontKind::Mono.family(),
                                                                ))
                                                                .color(palette.text),
                                                        )
                                                        .wrap(),
                                                    );
                                                }
                                                None => {
                                                    ui.label(
                                                        RichText::new(
                                                            "未自动检测到 Animate.exe，请手动选择程序路径",
                                                        )
                                                        .color(palette.warning)
                                                        .size(12.0),
                                                    );
                                                }
                                            }
                                        });
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui
                                                    .add(ButtonStyle::primary(
                                                        "立即启动",
                                                        palette,
                                                    ))
                                                    .on_hover_text(
                                                        "启动 Adobe Animate；已运行时只提示当前状态",
                                                    )
                                                    .clicked()
                                                {
                                                    launch_animate_now = true;
                                                }
                                                if ui
                                                    .add(ButtonStyle::secondary(
                                                        "选择程序…",
                                                        palette,
                                                    ))
                                                    .on_hover_text(
                                                        "手动指定 Animate.exe，适用于非默认安装目录",
                                                    )
                                                    .clicked()
                                                {
                                                    choose_animate_path = true;
                                                }
                                                if animate_configured
                                                    && ui
                                                        .add(ButtonStyle::secondary(
                                                            "自动检测",
                                                            palette,
                                                        ))
                                                        .clicked()
                                                {
                                                    self.settings.animate_path = None;
                                                    self.animate_path_checked = false;
                                                    preferences_changed = true;
                                                }
                                            },
                                        );
                                    });
                                    ui.add_space(SPACE_M);
                                    ui.horizontal(|ui| {
                                        if ui
                                            .add(ButtonStyle::secondary(
                                                "复制面板安装命令",
                                                palette,
                                            ))
                                            .on_hover_text("复制到剪贴板后，在仓库根目录的 PowerShell 中运行")
                                            .clicked()
                                        {
                                            copy_text = Some(
                                                "powershell -ExecutionPolicy Bypass -File .\\AnimatePanel\\install-panel-dev.ps1 -EnableDebugMode"
                                                    .to_string(),
                                            );
                                        }
                                        ui.label(
                                            RichText::new("需在仓库根目录运行，并确保 Animate 已关闭")
                                                .color(palette.faint)
                                                .size(11.0),
                                        );
                                    });
                                },
                            );

                            ui.add_space(SPACE_M);
                            glass_frame(palette, 20, Margin::same(18), GlassKind::Card).show(
                                ui,
                                |ui| {
                                    ui.set_width(ui.available_width());
                                    settings_section_header(
                                        ui,
                                        "关于 SequenceFX",
                                        "本地动画素材工作台 · 桌面端与 Animate CEP 面板协同。",
                                        palette,
                                    );
                                    ui.add_space(SPACE_M);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "版本 v{}",
                                                env!("CARGO_PKG_VERSION")
                                            ))
                                            .font(FontId::new(13.0, FontKind::Strong.family()))
                                            .color(palette.text),
                                        );
                                        ui.label(
                                            RichText::new("Rust · egui / eframe · SQLite")
                                                .color(palette.muted)
                                                .size(12.0),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui
                                                    .add(ButtonStyle::secondary(
                                                        "复制版本信息",
                                                        palette,
                                                    ))
                                                    .clicked()
                                                {
                                                    copy_text = Some(format!(
                                                        "SequenceFX v{} · Windows x64 · egui / eframe",
                                                        env!("CARGO_PKG_VERSION")
                                                    ));
                                                }
                                            },
                                        );
                                    });
                                    ui.add_space(SPACE_S);
                                    ui.label(
                                        RichText::new(
                                            "素材索引、原帧、成品代理帧与预览缓存全部保存在本机素材库目录，不会上传网络；与 Animate 的联动仅通过本机命名管道进行。",
                                        )
                                        .color(palette.muted)
                                        .size(12.0),
                                    );
                                    ui.add_space(SPACE_XS);
                                    ui.label(
                                        RichText::new(
                                            "MIT License · 偏好设置保存在程序同目录的 sequencefx.settings.json",
                                        )
                                        .color(palette.faint)
                                        .size(11.0),
                                    );
                                },
                            );
                ui.add_space(SPACE_M);
            });

        if reset_preferences {
            self.settings.reset_preferences();
            self.settings.save();
            self.palette = apply_theme(ctx, self.settings.theme);
            self.settings_usage = None;
            self.settings_usage_failed = false;
            self.animate_path_checked = false;
            ctx.clear_animations();
            ctx.request_repaint();
            self.notify("已恢复默认设置。", false);
        } else {
            if let Some(theme) = theme_choice {
                self.set_theme(ctx, theme);
                self.notify(format!("已切换主题：{}", theme.label()), false);
            }
            if preferences_changed {
                self.settings.save();
            }
        }
        if choose_animate_path {
            if let Some(path) = rfd::FileDialog::new()
                .set_title("选择 Adobe Animate 程序")
                .add_filter("Animate 可执行文件", &["exe"])
                .pick_file()
            {
                self.settings.animate_path = Some(path);
                self.settings.save();
                self.animate_path_checked = false;
                ctx.request_repaint();
                self.notify("已保存 Animate 程序路径。", false);
            }
        }
        if launch_animate_now {
            self.request_animate_launch();
        }
        if choose_library {
            self.choose_library();
        }
        if let Some(path) = reveal_path {
            if let Err(error) = std::process::Command::new("explorer").arg(&path).spawn() {
                self.notify(format!("无法打开目录：{error}"), true);
            }
        }
        if refresh_usage {
            self.settings_usage = None;
            self.settings_usage_failed = false;
        }
        if clear_cache {
            if let Some(library) = self.library.clone() {
                match library.clear_thumbnail_cache() {
                    Ok(freed) => {
                        self.thumbnails.clear();
                        self.thumbnail_requested.clear();
                        self.settings_usage = None;
                        self.settings_usage_failed = false;
                        self.notify(
                            format!("已清理缩略图缓存，释放 {}", format_bytes(freed)),
                            false,
                        );
                    }
                    Err(error) => self.notify(format!("清理缓存失败：{error}"), true),
                }
            }
        }
        if let Some(text) = copy_text {
            ctx.copy_text(text);
            self.notify("已复制到剪贴板。", false);
        }
    }

    fn render_toast(&mut self, ctx: &Context) {
        let Some(toast) = &self.toast else {
            return;
        };
        let palette = self.palette;
        let now = Instant::now();
        let scale = self.motion_scale();
        let (opacity, slide) = if scale > 0.0 {
            let appear =
                (now.duration_since(toast.created).as_secs_f32() / (0.18 * scale)).clamp(0.0, 1.0);
            let vanish = (toast.expires.saturating_duration_since(now).as_secs_f32()
                / (0.25 * scale))
                .clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - appear).powi(2);
            (eased.min(vanish), (1.0 - eased) * 12.0)
        } else {
            (1.0, 0.0)
        };
        if opacity < 1.0 || slide > 0.5 {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        egui::Area::new(egui::Id::new("toast"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, [0.0, -24.0 + slide])
            .show(ctx, |ui| {
                ui.set_opacity(opacity);
                Frame::new()
                    .fill(if toast.error {
                        palette.danger
                    } else {
                        palette.raised
                    })
                    .corner_radius(10)
                    .inner_margin(Margin::symmetric(16, 10))
                    .show(ui, |ui| {
                        ui.set_max_width((ctx.screen_rect().width() - 64.0).max(240.0));
                        let color = if toast.error {
                            Color32::WHITE
                        } else {
                            palette.text
                        };
                        ui.add(
                            egui::Label::new(RichText::new(&toast.message).color(color))
                                .wrap_mode(egui::TextWrapMode::Truncate),
                        )
                        .on_hover_text(&toast.message);
                    });
            });
    }

    fn render_review(&mut self, ctx: &Context) {
        if self.review.is_none() {
            return;
        }
        let palette = self.palette;
        let mut cancel = false;
        let mut submit = false;
        let mut remove_group: Option<usize> = None;
        let mut split_group: Option<usize> = None;
        let mut merge_checked = false;
        let mut new_split: Option<(usize, ReviewGroup)> = None;

        egui::Modal::new(egui::Id::new("import_review")).show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 64.0).clamp(520.0, 980.0));
            ui.set_max_height((ctx.screen_rect().height() - 72.0).max(420.0));
            let review = self.review.as_mut().expect("review checked above");
            ui.horizontal(|ui| {
                ui.label(RichText::new("导入检查").font(FontId::new(22.0, FontKind::Strong.family())));
                ui.label(RichText::new(format!("识别出 {} 个候选特效", review.groups.len())).color(palette.muted));
            });
            ui.add_space(SPACE_XS);
            ui.label(RichText::new("确认分组、帧率和名称。缺号不会生成空帧；重复编号、混合格式或混合尺寸必须先处理。").color(palette.muted).size(12.0));
            ui.add_space(SPACE_M);

            let checked_count = review.groups.iter().filter(|group| group.merge_checked).count();
            ui.horizontal(|ui| {
                if button_compact(ui, "合并标记分组", palette, false).clicked() && checked_count >= 2 {
                    merge_checked = true;
                }
                ui.label(RichText::new(format!("已标记 {checked_count} 组")).color(palette.muted).size(12.0));
            });
            ui.add_space(SPACE_S);

            ScrollArea::vertical()
                .id_salt("review_groups")
                .max_height((ctx.screen_rect().height() - 230.0).max(240.0))
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    for (index, group) in review.groups.iter_mut().enumerate() {
                        Frame::new()
                            .fill(palette.panel)
                            .corner_radius(10)
                            .inner_margin(Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut group.included, "导入");
                                    ui.checkbox(&mut group.merge_checked, "参与合并");
                                    ui.add(
                                        TextEdit::singleline(&mut group.name)
                                            .desired_width(230.0)
                                            .hint_text("特效名称"),
                                    );
                                    ui.label(RichText::new("帧率").color(palette.muted).size(12.0));
                                    ui.add(DragValue::new(&mut group.fps).range(1.0..=240.0).speed(1.0).suffix(" fps"));
                                    ui.add(TextEdit::singleline(&mut group.tags).desired_width(160.0).hint_text("标签，逗号分隔"));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(RichText::new(format!("{} 帧", group.group.frames.len())).color(palette.muted));
                                    });
                                });
                                ui.add_space(SPACE_XS);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(group.group.source_directory.display().to_string()).color(palette.faint).size(11.0));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui.add_enabled(!group.selected_frames.is_empty(), ButtonStyle::secondary("移除选中帧", palette)).clicked() {
                                            group.group.frames.retain(|frame| !group.selected_frames.contains(&frame.path));
                                            group.refresh();
                                        }
                                        let can_split = !group.selected_frames.is_empty() && group.selected_frames.len() < group.group.frames.len();
                                        if ui.add_enabled(can_split, ButtonStyle::secondary("拆为独立组", palette)).clicked() {
                                            split_group = Some(index);
                                        }
                                        if ui.add(ButtonStyle::secondary("忽略整组", palette)).clicked() {
                                            remove_group = Some(index);
                                        }
                                    });
                                });
                                for issue in &group.group.issues {
                                    let (text, blocking) = format_issue(issue);
                                    ui.colored_label(if blocking { palette.danger } else { palette.warning }, text);
                                }
                                if group.group.has_missing_frames() {
                                    ui.checkbox(&mut group.confirm_gaps, "我已知晓存在缺号；按现有图片连续排列，不插入空白帧");
                                }
                                ui.horizontal(|ui| {
                                    let label = if group.expanded { "收起帧列表" } else { "查看帧列表" };
                                    if ui.add(ButtonStyle::secondary(label, palette)).clicked() {
                                        group.expanded = !group.expanded;
                                    }
                                    ui.label(RichText::new("勾选图片后可移除或拆出").color(palette.faint).size(11.0));
                                });
                                if group.expanded {
                                    ScrollArea::vertical()
                                        .id_salt(("review_frames", index))
                                        .max_height(142.0)
                                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                                        .show(ui, |ui| {
                                            for frame in &group.group.frames {
                                                let checked = group.selected_frames.contains(&frame.path);
                                                let mut next = checked;
                                                ui.horizontal(|ui| {
                                                    ui.checkbox(&mut next, "");
                                                    let number = frame.number.map(|n| format!("#{n}")).unwrap_or_else(|| "单帧".into());
                                                    ui.label(RichText::new(format!("{number:>6}  {}", frame.original_name)).font(FontId::new(12.0, FontKind::Mono.family())));
                                                    ui.label(RichText::new(format!("{}×{} · {}", frame.width, frame.height, frame.extension.to_uppercase())).color(palette.muted).size(11.0));
                                                });
                                                if next != checked {
                                                    if next {
                                                        group.selected_frames.insert(frame.path.clone());
                                                    } else {
                                                        group.selected_frames.remove(&frame.path);
                                                    }
                                                }
                                            }
                                        });
                                }
                            });
                        ui.add_space(SPACE_S);
                    }
                });

            if let Some(index) = split_group {
                let group = &mut review.groups[index];
                let selected = std::mem::take(&mut group.selected_frames);
                let moving = group
                    .group
                    .frames
                    .iter()
                    .filter(|frame| selected.contains(&frame.path))
                    .cloned()
                    .collect::<Vec<_>>();
                group.group.frames.retain(|frame| !selected.contains(&frame.path));
                group.refresh();
                let mut new_group = ImportGroup {
                    name: format!("{}_拆分", group.name),
                    source_directory: group.group.source_directory.clone(),
                    frames: moving,
                    issues: Vec::new(),
                };
                new_group.refresh();
                let mut review_group = ReviewGroup::new(new_group);
                review_group.fps = group.fps;
                review_group.tags = group.tags.clone();
                new_split = Some((index + 1, review_group));
            }
            if let Some((index, group)) = new_split.take() {
                review.groups.insert(index.min(review.groups.len()), group);
            }
            if let Some(index) = remove_group {
                review.groups.remove(index);
            }
            if merge_checked {
                let mut first = None;
                let mut combined = Vec::new();
                let mut name = String::new();
                let mut fps = 24.0;
                let mut tags = String::new();
                let mut kept = Vec::new();
                for group in std::mem::take(&mut review.groups) {
                    if group.merge_checked {
                        if first.is_none() {
                            first = Some(group.group.source_directory.clone());
                            name = group.name.clone();
                            fps = group.fps;
                            tags = group.tags.clone();
                        }
                        combined.extend(group.group.frames);
                    } else {
                        kept.push(group);
                    }
                }
                if let Some(directory) = first {
                    combined.sort_by_key(frame_sort_key);
                    let mut merged = ImportGroup {
                        name: name.clone(),
                        source_directory: directory,
                        frames: combined,
                        issues: Vec::new(),
                    };
                    merged.refresh();
                    let mut review_group = ReviewGroup::new(merged);
                    review_group.name = name;
                    review_group.fps = fps;
                    review_group.tags = tags;
                    review_group.expanded = true;
                    kept.insert(0, review_group);
                }
                review.groups = kept;
            }

            ui.add_space(SPACE_M);
            ui.separator();
            ui.add_space(SPACE_S);
            let included = review.groups.iter().filter(|group| group.included).collect::<Vec<_>>();
            let ready = !included.is_empty() && included.iter().all(|group| group.is_ready());
            let problem_count = included.iter().filter(|group| !group.is_ready()).count();
            ui.horizontal(|ui| {
                if problem_count > 0 {
                    ui.label(RichText::new(format!("还有 {problem_count} 个分组需要确认或处理")).color(palette.warning));
                } else {
                    ui.label(RichText::new(format!("将导入 {} 个特效", included.len())).color(palette.muted));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled_ui(ready, |ui| {
                        if ui.add(ButtonStyle::primary("确认导入", palette)).clicked() {
                            submit = true;
                        }
                    });
                    if ui.add(ButtonStyle::secondary("取消", palette)).clicked() {
                        cancel = true;
                    }
                });
            });
        });
        if cancel {
            self.review = None;
        } else if submit {
            self.submit_import();
        }
    }

    fn render_background_import_confirm(&mut self, ctx: &Context) {
        let Some(pending) = self.pending_background_import.take() else {
            return;
        };
        let palette = self.palette;
        let mut confirm = false;
        let mut cancel = false;
        egui::Modal::new(egui::Id::new("background_folder_confirm")).show(ctx, |ui| {
            ui.set_width(470.0);
            ui.label(
                RichText::new("收录整个背景文件夹？")
                    .font(FontId::new(19.0, FontKind::Strong.family())),
            );
            ui.add_space(SPACE_S);
            ui.label(format!(
                "发现 {} 张 PNG / JPEG / WebP 图片。只会登记路径和分类，不会复制、移动或修改原图。",
                pending.file_count
            ));
            ui.add_space(SPACE_S);
            ui.label(
                RichText::new("如果只是测试功能，建议取消后使用“选择图片”挑几张。")
                    .color(palette.muted)
                    .size(12.0),
            );
            ui.add_space(SPACE_L);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(ButtonStyle::primary(
                        &format!("收录 {} 张", pending.file_count),
                        palette,
                    ))
                    .clicked()
                {
                    confirm = true;
                }
                if ui.add(ButtonStyle::secondary("取消", palette)).clicked() {
                    cancel = true;
                }
            });
        });
        if confirm {
            self.add_background_inputs(pending.inputs);
        } else if !cancel {
            self.pending_background_import = Some(pending);
        }
    }

    fn render_background_editor(&mut self, ctx: &Context) {
        let Some((id, mut form)) = self.editing_background.take() else {
            return;
        };
        let Some(asset) = self
            .backgrounds
            .iter()
            .find(|asset| asset.id == id)
            .cloned()
        else {
            return;
        };
        let palette = self.palette;
        let library = self.library.clone();
        let mut save = false;
        let mut favorite = false;
        let mut trash = false;
        let mut close = false;
        egui::Modal::new(egui::Id::new("background_editor")).show(ctx, |ui| {
            ui.set_width(760.0);
            ui.label(RichText::new("背景素材").font(FontId::new(21.0, FontKind::Strong.family())));
            ui.label(
                RichText::new(asset.path.display().to_string())
                    .color(palette.faint)
                    .size(11.0),
            );
            ui.add_space(SPACE_M);
            ui.horizontal_top(|ui| {
                let (preview, _) = ui.allocate_exact_size(egui::vec2(330.0, 248.0), Sense::hover());
                let painter = ui.painter_at(preview);
                painter.rect_filled(preview, 10.0, palette.panel);
                paint_checker(&painter, preview);
                if let Some(texture) = self.thumbnails.get(&(-id)) {
                    paint_cover_image(&painter, texture, preview);
                } else {
                    painter.text(
                        preview.center(),
                        Align2::CENTER_CENTER,
                        "正在读取原图…",
                        FontId::proportional(13.0),
                        palette.muted,
                    );
                }
                ui.add_space(SPACE_L);
                ui.vertical(|ui| {
                    ui.set_width(360.0);
                    field_label(ui, "显示名称", palette);
                    ui.add(TextEdit::singleline(&mut form.name).desired_width(f32::INFINITY));
                    ui.add_space(SPACE_M);
                    field_label(ui, "背景类型", palette);
                    let previous_subtype = form.subtype.clone();
                    ComboBox::from_id_salt("edit_background_subtype")
                        .selected_text(if form.subtype == "season" {
                            "季节"
                        } else {
                            "具体场景"
                        })
                        .width(140.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut form.subtype, "scene".into(), "具体场景");
                            ui.selectable_value(&mut form.subtype, "season".into(), "季节");
                        });
                    if form.subtype == "season"
                        && previous_subtype != "season"
                        && !matches!(form.group_name.as_str(), "春" | "夏" | "秋" | "冬")
                    {
                        form.group_name = "春".into();
                    }
                    ui.add_space(SPACE_M);
                    if form.subtype == "season" {
                        field_label(ui, "季节", palette);
                        ComboBox::from_id_salt("edit_background_season")
                            .selected_text(if form.group_name.is_empty() {
                                "选择季节".to_string()
                            } else {
                                form.group_name.clone()
                            })
                            .width(140.0)
                            .show_ui(ui, |ui| {
                                for season in ["春", "夏", "秋", "冬"] {
                                    ui.selectable_value(
                                        &mut form.group_name,
                                        season.into(),
                                        season,
                                    );
                                }
                            });
                    } else {
                        field_label(ui, "具体场景", palette);
                        ui.add(
                            TextEdit::singleline(&mut form.group_name)
                                .hint_text("例如：森林、城镇、教室")
                                .desired_width(f32::INFINITY),
                        );
                    }
                    ui.add_space(SPACE_M);
                    field_label(ui, "备注", palette);
                    ui.add(
                        TextEdit::multiline(&mut form.notes)
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    );
                });
            });
            ui.add_space(SPACE_L);
            ui.horizontal(|ui| {
                if ui.add(ButtonStyle::primary("保存信息", palette)).clicked() {
                    save = true;
                }
                let label = if asset.favorite {
                    "取消收藏"
                } else {
                    "收藏"
                };
                if ui.add(ButtonStyle::secondary(label, palette)).clicked() {
                    favorite = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(ButtonStyle::danger("移到回收站", palette)).clicked() {
                        trash = true;
                    }
                    if ui.add(ButtonStyle::secondary("关闭", palette)).clicked() {
                        close = true;
                    }
                });
            });
        });

        if let Some(library) = library {
            if save {
                let patch = BackgroundPatch {
                    name: Some(form.name.clone()),
                    subtype: Some(form.subtype.clone()),
                    group_name: Some(form.group_name.clone()),
                    favorite: None,
                    notes: Some(form.notes.clone()),
                };
                match library.update_background(id, patch) {
                    Ok(()) => {
                        self.refresh();
                        self.notify("背景信息已保存。", false);
                    }
                    Err(error) => self.notify(error.to_string(), true),
                }
                self.editing_background = None;
            } else if favorite {
                let patch = BackgroundPatch {
                    favorite: Some(!asset.favorite),
                    ..Default::default()
                };
                match library.update_background(id, patch) {
                    Ok(()) => {
                        self.refresh();
                        self.editing_background = Some((id, form));
                    }
                    Err(error) => {
                        self.notify(error.to_string(), true);
                        self.editing_background = Some((id, form));
                    }
                }
            } else if trash {
                match library.move_background_to_trash(id) {
                    Ok(()) => {
                        self.refresh();
                        self.notify("背景索引已移到回收站，原图未改动。", false);
                    }
                    Err(error) => self.notify(error.to_string(), true),
                }
                self.editing_background = None;
            } else if !close {
                self.editing_background = Some((id, form));
            }
        }
    }

    fn render_character_template_rename(&mut self, ctx: &Context) {
        let Some((template_id, mut name)) = self.editing_character_template.take() else {
            return;
        };
        let palette = self.palette;
        let template_exists = self
            .character_templates
            .iter()
            .any(|template| template.id == template_id);
        if !template_exists {
            return;
        }
        let mut save = false;
        let mut cancel = false;
        egui::Modal::new(egui::Id::new("character_template_rename")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.label(
                RichText::new("重命名角色合成母版")
                    .font(FontId::new(19.0, FontKind::Strong.family())),
            );
            ui.add_space(SPACE_S);
            ui.label(
                RichText::new("推荐格式：角色名 · 动作名。保存后会同步所有由该母版生成的成品卡片名称和角色筛选分组。")
                    .color(palette.muted)
                    .size(12.0),
            );
            ui.add_space(SPACE_M);
            ui.add(
                TextEdit::singleline(&mut name)
                    .hint_text("例如：修仙-女 · 基础动作")
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(SPACE_L);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(ButtonStyle::primary("保存并同步", palette)).clicked() {
                    save = true;
                }
                if ui.add(ButtonStyle::secondary("取消", palette)).clicked() {
                    cancel = true;
                }
            });
        });
        if save {
            let trimmed = name.trim().to_string();
            if trimmed.is_empty() {
                self.notify("母版名称不能为空。", true);
                self.editing_character_template = Some((template_id, name));
                return;
            }
            if let Some(library) = self.library.clone() {
                match library.rename_character_template(template_id, &trimmed) {
                    Ok(count) => {
                        self.refresh();
                        self.notify(format!("母版已重命名，并同步 {count} 张成品卡片。"), false);
                    }
                    Err(error) => {
                        self.notify(error.to_string(), true);
                        self.editing_character_template = Some((template_id, name));
                    }
                }
            }
        } else if !cancel {
            self.editing_character_template = Some((template_id, name));
        }
    }

    fn render_purge_confirm(&mut self, ctx: &Context) {
        let Some(items) = self.confirm_purge.clone() else {
            return;
        };
        if items.is_empty() {
            self.confirm_purge = None;
            return;
        }
        let labels = items
            .iter()
            .map(|item| self.trash_item_label(*item))
            .collect::<Vec<_>>();
        let palette = self.palette;
        let mut close = false;
        let mut purge = false;
        egui::Modal::new(egui::Id::new("purge_confirm")).show(ctx, |ui| {
            ui.set_width(480.0);
            ui.label(
                RichText::new(if items.len() == 1 {
                    "彻底删除这 1 项？".to_string()
                } else {
                    format!("彻底删除所选的 {} 项？", items.len())
                })
                .font(FontId::new(19.0, FontKind::Strong.family())),
            );
            ui.add_space(SPACE_S);
            if labels.len() == 1 {
                ui.label(format!("“{}”将被永久清理，无法恢复。", labels[0]));
            } else {
                ui.label("以下内容将被永久清理，无法恢复：");
                ui.add_space(SPACE_XS);
                for label in labels.iter().take(5) {
                    ui.label(RichText::new(format!("· {label}")).color(palette.muted));
                }
                if labels.len() > 5 {
                    ui.label(
                        RichText::new(format!("以及另外 {} 项", labels.len() - 5))
                            .color(palette.faint),
                    );
                }
            }
            ui.add_space(SPACE_S);
            ui.label(
                RichText::new(
                    "特效原帧与成品 FLA 会清理无其他引用的管理副本；源 FLA、背景原图不会删除。",
                )
                .color(palette.muted)
                .size(12.0),
            );
            ui.add_space(SPACE_L);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(ButtonStyle::danger(
                        &if items.len() == 1 {
                            "彻底删除".to_string()
                        } else {
                            format!("彻底删除 {} 项", items.len())
                        },
                        palette,
                    ))
                    .clicked()
                {
                    purge = true;
                }
                if ui.add(ButtonStyle::secondary("取消", palette)).clicked() {
                    close = true;
                }
            });
        });
        if purge {
            self.confirm_purge = None;
            self.purge_trash_items(&items);
        } else if close {
            self.confirm_purge = None;
        }
    }
}

/// Animation duration (seconds) for chrome motion, scaled by the user's motion setting.
fn motion_time(ctx: &Context, base_seconds: f32) -> f32 {
    let scale = ctx
        .data(|data| data.get_temp::<f32>(Id::new("sfx-motion-scale")))
        .unwrap_or(1.0);
    base_seconds * scale
}

/// Eased 0..=1 hover amount so card shadows and fills animate instead of snapping.
fn hover_progress(ui: &egui::Ui, hovered: bool, id_source: impl std::hash::Hash) -> f32 {
    let id = ui.id().with(("hover", id_source));
    ui.ctx()
        .animate_bool_with_time(id, hovered, motion_time(ui.ctx(), 0.16))
}

fn request_preview_index(app: &mut SequenceFxApp, index: usize) {
    let Some(preview) = app.preview.as_mut() else {
        return;
    };
    if preview.textures.contains_key(&index) || !preview.requested.insert(index) {
        return;
    }
    if let Some(path) = preview.paths.get(index).cloned() {
        app.preview_decoder.request(preview.generation, index, path);
    }
}

#[derive(Clone, Copy)]
struct ButtonStyle;

impl ButtonStyle {
    fn primary(label: &str, palette: Palette) -> egui::Button<'static> {
        let text = RichText::new(label.to_string())
            .color(palette.on_accent)
            .family(FontKind::Strong.family());
        egui::Button::new(text)
            .fill(palette.accent)
            .stroke(Stroke::NONE)
            .corner_radius(12)
    }

    fn secondary(label: &str, palette: Palette) -> egui::Button<'static> {
        egui::Button::new(RichText::new(label.to_string()).color(palette.text))
            .fill(palette.raised)
            .stroke(Stroke::new(1.0_f32, palette.glass_border))
            .corner_radius(12)
    }

    fn glass(label: &str, palette: Palette) -> egui::Button<'static> {
        egui::Button::new(RichText::new(label.to_string()).color(palette.text))
            .fill(palette.raised)
            .stroke(Stroke::new(1.0_f32, palette.glass_border))
            .corner_radius(14)
    }

    fn danger(label: &str, palette: Palette) -> egui::Button<'static> {
        egui::Button::new(RichText::new(label.to_string()).color(palette.danger))
            .fill(palette.danger.gamma_multiply(0.12))
            .stroke(Stroke::new(1.0_f32, palette.danger.gamma_multiply(0.38)))
            .corner_radius(12)
    }
}

fn button_compact(
    ui: &mut egui::Ui,
    label: &str,
    palette: Palette,
    primary: bool,
) -> egui::Response {
    let button = if primary {
        ButtonStyle::primary(label, palette)
    } else {
        ButtonStyle::secondary(label, palette)
    };
    ui.add(button)
}

fn filter_pill(ui: &mut egui::Ui, label: &str, selected: bool, palette: Palette) -> bool {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .color(if selected {
                    palette.accent
                } else {
                    palette.muted
                })
                .size(12.0),
        )
        .fill(if selected {
            palette.selected
        } else {
            palette.panel
        })
        .stroke(if selected {
            Stroke::new(1.0_f32, palette.accent.gamma_multiply(0.38))
        } else {
            Stroke::new(1.0_f32, palette.glass_border)
        })
        .corner_radius(16),
    )
    .clicked()
}

fn segment_tab(ui: &mut egui::Ui, label: &str, selected: bool, palette: Palette) -> bool {
    ui.add_sized(
        [94.0, 32.0],
        egui::Button::new(
            RichText::new(label)
                .color(if selected {
                    palette.accent
                } else {
                    palette.muted
                })
                .family(FontKind::Strong.family()),
        )
        .fill(if selected {
            palette.selected
        } else {
            Color32::TRANSPARENT
        })
        .stroke(Stroke::NONE)
        .corner_radius(12),
    )
    .clicked()
}

/// Top-bar navigation tab. The accent pill behind the selected tab is painted separately by
/// the caller so it can slide between tabs.
fn nav_tab(
    ui: &mut egui::Ui,
    label: &str,
    selected: bool,
    palette: Palette,
) -> (egui::Rect, egui::Response) {
    let width = if label.chars().count() > 2 {
        60.0
    } else {
        48.0
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let hover_t = hover_progress(ui, response.hovered(), ("nav-tab", label));
    if hover_t > 0.005 && !selected {
        ui.painter().rect_filled(
            rect,
            12.0,
            palette.raised.lerp_to_gamma(palette.hover, hover_t),
        );
    }
    let color = if selected {
        palette.accent
    } else {
        palette.muted.lerp_to_gamma(palette.text, hover_t)
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::new(14.0, FontKind::Strong.family()),
        color,
    );
    (rect, response)
}

/// Compact theme switch with a mini colour swatch, echoing the reference theme chips.
fn theme_switch_button(ui: &mut egui::Ui, theme: ThemeKind, palette: Palette) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(74.0, 36.0), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let hovered = hover_progress(ui, response.hovered(), "theme-switch");
    let painter = ui.painter_at(rect);
    painter.rect_filled(
        rect,
        14.0,
        palette.raised.lerp_to_gamma(palette.hover, hovered),
    );
    painter.rect_stroke(
        rect.shrink(0.5),
        13.5,
        Stroke::new(1.0_f32, palette.glass_border),
        egui::StrokeKind::Inside,
    );
    let preview = Palette::new(theme);
    let swatch = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 22.0, rect.center().y),
        Vec2::splat(11.0),
    );
    painter.rect_filled(swatch, 3.5, preview.canvas);
    painter.rect_stroke(
        swatch.shrink(0.5),
        3.0,
        Stroke::new(1.0_f32, preview.accent.gamma_multiply(0.85)),
        egui::StrokeKind::Inside,
    );
    painter.circle_filled(swatch.center(), 2.2, preview.accent);
    painter.text(
        egui::pos2(rect.left() + 33.0, rect.center().y),
        Align2::LEFT_CENTER,
        theme.short_label(),
        FontId::new(13.0, FontKind::Body.family()),
        palette.text,
    );
    response
}

fn category_label(category: AssetCategory) -> &'static str {
    match category {
        AssetCategory::Effect => "特效",
        AssetCategory::Character => "角色",
        AssetCategory::Background => "背景",
    }
}

fn category_badge_label(effect: &Effect) -> &'static str {
    match (effect.category, effect.subtype.as_deref()) {
        (AssetCategory::Effect, _) => "特效",
        (AssetCategory::Character, Some("dynamic_action")) => "角色 · 动态",
        (AssetCategory::Character, _) => "角色 · 静态",
        (AssetCategory::Background, Some("season")) => "背景 · 季节",
        (AssetCategory::Background, _) => "背景 · 场景",
    }
}

fn default_subtype(category: AssetCategory) -> &'static str {
    match category {
        AssetCategory::Effect => "",
        AssetCategory::Character => "static_action",
        AssetCategory::Background => "scene",
    }
}

fn expression_texture_key(item_id: i64, frame: usize) -> i64 {
    5_000_000_000_000 + item_id.saturating_mul(1_000) + frame as i64
}

fn visible_expression(item: &sequencefx_core::ExpressionItem) -> bool {
    item.suggested && item.preview_status != "failed"
}

fn variant_texture_key(variant_id: i64, frame: usize) -> i64 {
    6_000_000_000_000 + variant_id.saturating_mul(1_000) + frame as i64
}

fn character_subtype_label(subtype: &str) -> &'static str {
    if subtype == "dynamic_action" {
        "动态动作"
    } else {
        "静态动作"
    }
}

fn expression_item_card(
    ui: &mut egui::Ui,
    item: &sequencefx_core::ExpressionItem,
    thumbnail: Option<&TextureHandle>,
    palette: Palette,
    width: f32,
    background: StageBackground,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 178.0), Sense::click());
    let painter = ui.painter_at(rect);
    let hovered = hover_progress(ui, response.hovered(), ("expression-card", item.id));
    paint_glass_card(&painter, rect, 18.0, palette, hovered, response.has_focus());
    let preview = egui::Rect::from_min_size(
        rect.min + Vec2::new(8.0, 8.0),
        Vec2::new(width - 16.0, 88.0),
    );
    paint_stage_backdrop(&painter, preview, 12.0, background, palette);
    if let Some(texture) = thumbnail {
        let base = texture.size_vec2();
        let scale = fit_scale(base, preview.size() * 0.88);
        painter.image(
            texture.id(),
            egui::Rect::from_center_size(preview.center(), base * scale),
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        let initial = item.display_name.chars().next().unwrap_or('表').to_string();
        painter.text(
            preview.center(),
            Align2::CENTER_CENTER,
            initial,
            FontId::new(30.0, FontKind::Strong.family()),
            if item.suggested {
                palette.accent
            } else {
                palette.faint
            },
        );
    }
    let badge = if item.subtype == "dynamic_action" {
        "循环"
    } else {
        "静态"
    };
    let badge_rect =
        egui::Rect::from_min_size(preview.min + Vec2::new(6.0, 6.0), Vec2::new(42.0, 20.0));
    painter.rect_filled(badge_rect, 8.0, palette.canvas_glass);
    painter.text(
        badge_rect.center(),
        Align2::CENTER_CENTER,
        badge,
        FontId::proportional(11.0),
        palette.muted,
    );
    let color = if item.suggested {
        palette.text
    } else {
        palette.faint
    };
    painter.text(
        egui::pos2(rect.left() + 10.0, preview.bottom() + 9.0),
        Align2::LEFT_TOP,
        truncate_text(&item.display_name, (width - 20.0) / 14.0),
        FontId::new(14.0, FontKind::Strong.family()),
        color,
    );
    let preview_note = match item.preview_status.as_str() {
        "ready" => format!("{} 帧 · 真实动画预览", item.preview_frame_count),
        "queued" => "等待 Animate 生成预览".to_string(),
        "rendering" => "Animate 正在导出透明帧".to_string(),
        "failed" => "预览失败 · 可重新生成".to_string(),
        _ => format!("{} 帧 · 尚未生成真实预览", item.frame_count),
    };
    painter.text(
        egui::pos2(rect.left() + 10.0, preview.bottom() + 34.0),
        Align2::LEFT_TOP,
        preview_note,
        FontId::proportional(11.0),
        palette.muted,
    );
    painter.text(
        egui::pos2(rect.left() + 10.0, preview.bottom() + 54.0),
        Align2::LEFT_TOP,
        truncate_text(&item.symbol_name, (width - 20.0) / 11.0),
        FontId::new(10.0, FontKind::Mono.family()),
        palette.faint,
    );
    response.on_hover_text(format!(
        "{}\nAnimate 库符号：{}\n{} · 源时间轴 {} 帧\n{}\n单击复制符号名",
        item.display_name,
        item.symbol_name,
        if item.subtype == "dynamic_action" {
            "多帧循环"
        } else {
            "静态单帧"
        },
        item.frame_count,
        if item.preview_error.is_empty() {
            "预览状态见卡片".to_string()
        } else {
            format!("预览错误：{}", item.preview_error)
        }
    ))
}

#[derive(Clone)]
struct CharacterGroup<'a> {
    name: String,
    variants: Vec<&'a CharacterVariant>,
}

fn group_variants_by_character<'a>(variants: &[&'a CharacterVariant]) -> Vec<CharacterGroup<'a>> {
    let mut grouped = std::collections::BTreeMap::<String, Vec<&'a CharacterVariant>>::new();
    for variant in variants {
        let name = variant.character_name.trim();
        let key = if name.is_empty() {
            "未命名角色"
        } else {
            name
        }
        .to_string();
        grouped.entry(key).or_default().push(*variant);
    }
    grouped
        .into_iter()
        .map(|(name, variants)| CharacterGroup { name, variants })
        .collect()
}

fn group_action_summary(variants: &[&CharacterVariant]) -> String {
    let dynamic = variants
        .iter()
        .filter(|variant| variant.subtype == "dynamic_action")
        .count();
    if dynamic == 0 {
        format!("{} 个成品动作", variants.len())
    } else {
        format!(
            "{} 个动作 · 静 {} / 动 {}",
            variants.len(),
            variants.len().saturating_sub(dynamic),
            dynamic
        )
    }
}

fn gallery_variant_title(variant: &CharacterVariant, character_name: &str) -> String {
    let short = variant
        .name
        .strip_prefix(character_name)
        .map(|value| value.trim_matches(|ch: char| matches!(ch, '_' | '·' | '-' | '—' | ' ')))
        .unwrap_or(variant.name.as_str());
    if short.is_empty() {
        variant.name.clone()
    } else {
        short.to_string()
    }
}

fn perspective_points(rect: egui::Rect, tilt: f32, sign: f32) -> [egui::Pos2; 4] {
    if sign >= 0.0 {
        [
            egui::pos2(rect.left(), rect.top() - tilt),
            egui::pos2(rect.right(), rect.top() + tilt),
            egui::pos2(rect.right(), rect.bottom() - tilt),
            egui::pos2(rect.left(), rect.bottom() + tilt),
        ]
    } else {
        [
            egui::pos2(rect.left(), rect.top() + tilt),
            egui::pos2(rect.right(), rect.top() - tilt),
            egui::pos2(rect.right(), rect.bottom() + tilt),
            egui::pos2(rect.left(), rect.bottom() - tilt),
        ]
    }
}

fn paint_gallery_image(
    painter: &egui::Painter,
    bounds: egui::Rect,
    texture: Option<&TextureHandle>,
    character_name: &str,
    fallback_color: Color32,
    perspective: bool,
    tilt: f32,
    opacity: f32,
) {
    let signed_opacity = opacity;
    let opacity = signed_opacity.abs().clamp(0.0, 1.0);
    if let Some(texture) = texture {
        let base = texture.size_vec2();
        let scale = fit_scale(base, bounds.size() * 0.94);
        let image_rect = egui::Rect::from_center_size(bounds.center(), base * scale);
        if perspective {
            let sign = if signed_opacity < 0.0 { -1.0 } else { 1.0 };
            let points = perspective_points(image_rect, tilt, sign);
            paint_quad_texture(painter, points, texture, opacity);
        } else {
            painter.image(
                texture.id(),
                image_rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::from_white_alpha((255.0 * opacity) as u8),
            );
        }
    } else {
        let initial = character_name
            .chars()
            .find(|ch| !ch.is_whitespace())
            .unwrap_or('角')
            .to_string();
        painter.text(
            bounds.center(),
            Align2::CENTER_CENTER,
            initial,
            FontId::new(
                (bounds.height() * 0.34).clamp(30.0, 64.0),
                FontKind::Strong.family(),
            ),
            with_opacity(fallback_color, opacity),
        );
    }
}

fn with_opacity(color: Color32, opacity: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        (color.a() as f32 * opacity.clamp(0.0, 1.0)).round() as u8,
    )
}

fn ellipse_points(center: egui::Pos2, radii: Vec2, segments: usize) -> Vec<egui::Pos2> {
    (0..segments)
        .map(|index| {
            let angle = std::f32::consts::TAU * index as f32 / segments as f32;
            egui::pos2(
                center.x + radii.x * angle.cos(),
                center.y + radii.y * angle.sin(),
            )
        })
        .collect()
}

/// A shallow circular turntable shown as an ellipse beneath the focused character.
fn paint_character_platform(
    painter: &egui::Painter,
    center: egui::Pos2,
    radius_x: f32,
    tone: CharacterTone,
    palette: Palette,
    position: f32,
    dragging: bool,
) {
    let radius_y = radius_x * 0.098;
    let radii = Vec2::new(radius_x, radius_y);
    let interaction = if dragging { 1.0 } else { 0.82 };
    let base = tone.base;

    paint_soft_ellipse_glow(
        painter,
        center,
        Vec2::new(radius_x * 1.34, radius_y * 2.45),
        Color32::from_rgba_unmultiplied(
            base.r(),
            base.g(),
            base.b(),
            if palette.dark {
                (72.0 * interaction) as u8
            } else {
                (42.0 * interaction) as u8
            },
        ),
    );

    // Dark lower ellipse gives the glowing disc a shallow physical edge.
    let side = center + Vec2::new(0.0, 8.0);
    paint_elliptical_disc(
        painter,
        side,
        radii * 1.015,
        Color32::from_rgba_unmultiplied(
            (base.r() as f32 * 0.42) as u8,
            (base.g() as f32 * 0.42) as u8,
            (base.b() as f32 * 0.42) as u8,
            if palette.dark { 224 } else { 190 },
        ),
        Color32::from_rgba_unmultiplied(
            (base.r() as f32 * 0.32) as u8,
            (base.g() as f32 * 0.32) as u8,
            (base.b() as f32 * 0.32) as u8,
            if palette.dark { 190 } else { 140 },
        ),
        Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), 36),
    );

    let center_alpha = if palette.dark { 112 } else { 70 };
    paint_elliptical_disc(
        painter,
        center,
        radii,
        Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), center_alpha),
        Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), center_alpha / 2),
        Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), 18),
    );
    paint_elliptical_disc(
        painter,
        center,
        radii * 0.56,
        Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), 78),
        Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), 34),
        Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), 8),
    );

    painter.add(egui::Shape::closed_line(
        ellipse_points(center, radii, 72),
        Stroke::new(
            1.35_f32,
            Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), 172),
        ),
    ));
    painter.add(egui::Shape::closed_line(
        ellipse_points(center, radii * 0.78, 64),
        Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), 74),
        ),
    ));

    // Tick marks rotate with the gallery position so dragging reads as turning the plinth.
    let phase = position * std::f32::consts::TAU / 8.0;
    for index in 0..32 {
        let angle = std::f32::consts::TAU * index as f32 / 32.0 + phase;
        let inner = 0.72;
        let outer = if index % 4 == 0 { 0.90 } else { 0.83 };
        let start = egui::pos2(
            center.x + radius_x * inner * angle.cos(),
            center.y + radius_y * inner * angle.sin(),
        );
        let end = egui::pos2(
            center.x + radius_x * outer * angle.cos(),
            center.y + radius_y * outer * angle.sin(),
        );
        let alpha = if index % 4 == 0 { 148 } else { 64 };
        painter.line_segment(
            [start, end],
            Stroke::new(
                if index % 4 == 0 { 1.5_f32 } else { 1.0_f32 },
                Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), alpha),
            ),
        );
    }

    let upper_arc = (0..=30)
        .map(|index| {
            let angle = std::f32::consts::PI + std::f32::consts::PI * index as f32 / 30.0;
            egui::pos2(
                center.x + radius_x * 0.94 * angle.cos(),
                center.y + radius_y * 0.94 * angle.sin(),
            )
        })
        .collect::<Vec<_>>();
    painter.add(egui::Shape::line(
        upper_arc,
        Stroke::new(
            1.1_f32,
            with_opacity(palette.glass_border, if palette.dark { 0.9 } else { 0.62 }),
        ),
    ));
}

fn variant_card(
    ui: &mut egui::Ui,
    variant: &CharacterVariant,
    thumbnail: Option<&TextureHandle>,
    palette: Palette,
    width: f32,
    tone: CharacterTone,
    character_name: &str,
    selected: bool,
    selecting: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 210.0), Sense::click());
    let painter = ui.painter_at(rect);
    let hovered = hover_progress(ui, response.hovered(), ("variant-card", variant.id));
    paint_character_surface(
        &painter,
        rect,
        18.0,
        palette,
        tone,
        hovered,
        selected || response.has_focus(),
    );
    let preview = egui::Rect::from_min_size(
        rect.min + Vec2::new(8.0, 8.0),
        Vec2::new(width - 16.0, 112.0),
    );
    painter.rect_filled(preview, 12.0, tone.preview);
    painter.rect_stroke(
        preview.shrink(0.5),
        11.5,
        Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(tone.base.r(), tone.base.g(), tone.base.b(), 52),
        ),
        egui::StrokeKind::Inside,
    );
    if let Some(texture) = thumbnail {
        let base = texture.size_vec2();
        let scale = fit_scale(base, preview.size() * 0.92);
        painter.image(
            texture.id(),
            egui::Rect::from_center_size(preview.center(), base * scale),
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        let initial = variant
            .expression_name
            .chars()
            .next()
            .unwrap_or('成')
            .to_string();
        painter.text(
            preview.center(),
            Align2::CENTER_CENTER,
            if variant.preview_status == "failed" {
                "!"
            } else {
                &initial
            },
            FontId::new(34.0, FontKind::Strong.family()),
            if variant.preview_status == "failed" {
                palette.danger
            } else {
                tone.base
            },
        );
    }
    let badge = if variant.subtype == "dynamic_action" {
        "成品 · 动态"
    } else {
        "成品 · 静态"
    };
    let badge_rect =
        egui::Rect::from_min_size(preview.min + Vec2::new(6.0, 6.0), Vec2::new(72.0, 20.0));
    painter.rect_filled(badge_rect, 8.0, palette.canvas_glass);
    painter.text(
        badge_rect.center(),
        Align2::CENTER_CENTER,
        badge,
        FontId::proportional(11.0),
        palette.muted,
    );
    if selecting || selected {
        let check_center = egui::pos2(preview.right() - 17.0, preview.top() + 17.0);
        if selected {
            painter.circle_filled(check_center, 9.0, palette.accent);
            painter.line_segment(
                [
                    check_center + Vec2::new(-4.0, 0.0),
                    check_center + Vec2::new(-1.2, 3.0),
                ],
                Stroke::new(1.6_f32, palette.on_accent),
            );
            painter.line_segment(
                [
                    check_center + Vec2::new(-1.2, 3.0),
                    check_center + Vec2::new(4.0, -3.0),
                ],
                Stroke::new(1.6_f32, palette.on_accent),
            );
        } else {
            painter.circle_filled(check_center, 9.0, palette.shell_glass);
            painter.circle_stroke(
                check_center,
                9.0,
                Stroke::new(1.2_f32, palette.muted.gamma_multiply(0.8)),
            );
        }
    }
    painter.text(
        egui::pos2(rect.left() + 10.0, preview.bottom() + 10.0),
        Align2::LEFT_TOP,
        truncate_text(
            &gallery_variant_title(variant, character_name),
            (width - 20.0) / 14.0,
        ),
        FontId::new(14.0, FontKind::Strong.family()),
        palette.text,
    );
    let status = match variant.preview_status.as_str() {
        "ready" => format!(
            "{}{} 帧 · {} × {}",
            if variant.mirror_expression {
                "镜像 · "
            } else {
                ""
            },
            variant.preview_frame_count,
            variant.preview_width,
            variant.preview_height
        ),
        "queued" | "rendering" => "Animate 正在合成成品".to_string(),
        "failed" => "生成失败 · 可重新加入任务".to_string(),
        _ => format!("{} 帧 · 等待合成", variant.frame_count),
    };
    painter.text(
        egui::pos2(rect.left() + 10.0, preview.bottom() + 34.0),
        Align2::LEFT_TOP,
        status,
        FontId::proportional(11.0),
        palette.muted,
    );
    painter.text(
        egui::pos2(rect.left() + 10.0, preview.bottom() + 58.0),
        Align2::LEFT_TOP,
        truncate_text(&variant.symbol_name, (width - 20.0) / 11.0),
        FontId::new(10.0, FontKind::Mono.family()),
        palette.faint,
    );
    response.on_hover_text(format!(
        "{}\n成品符号：{}\n来源：{} / {}\n{}\n右键打开操作菜单{}",
        variant.name,
        variant.symbol_name,
        variant.action_name,
        variant.expression_name,
        if selecting {
            "单击切换选中 · Shift+单击连选 · Delete 移到回收站"
        } else {
            "单击复制符号名 · Ctrl+点击可多选"
        },
        if variant.preview_error.is_empty() {
            String::new()
        } else {
            format!("\n错误：{}", variant.preview_error)
        }
    ))
}

fn background_card(
    ui: &mut egui::Ui,
    asset: &BackgroundAsset,
    thumbnail: Option<&TextureHandle>,
    palette: Palette,
    width: f32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 232.0), Sense::click());
    let painter = ui.painter_at(rect);
    let hovered = hover_progress(ui, response.hovered(), ("bg-card", asset.id));
    paint_glass_card(&painter, rect, 18.0, palette, hovered, response.has_focus());
    let preview = egui::Rect::from_min_size(
        rect.min + Vec2::new(8.0, 8.0),
        Vec2::new(width - 16.0, 136.0),
    );
    painter.rect_filled(
        preview,
        6.0,
        if palette.dark {
            Color32::from_rgb(20, 22, 24)
        } else {
            Color32::from_rgb(230, 230, 225)
        },
    );
    if let Some(texture) = thumbnail {
        paint_cover_image(&painter, texture, preview);
    } else {
        painter.text(
            preview.center(),
            Align2::CENTER_CENTER,
            "载入预览",
            FontId::proportional(12.0),
            palette.faint,
        );
    }
    let badge_text = if asset.subtype == "season" {
        format!("季节 · {}", asset.group_name)
    } else {
        "具体场景".to_string()
    };
    let badge_rect = egui::Rect::from_min_size(
        preview.min + Vec2::new(6.0, 6.0),
        Vec2::new(
            if asset.subtype == "season" {
                74.0
            } else {
                58.0
            },
            20.0,
        ),
    );
    painter.rect_filled(badge_rect, 8.0, palette.canvas_glass);
    painter.text(
        badge_rect.center(),
        Align2::CENTER_CENTER,
        badge_text,
        FontId::proportional(11.0),
        palette.muted,
    );
    painter.text(
        egui::pos2(rect.left() + 10.0, preview.bottom() + 10.0),
        Align2::LEFT_TOP,
        truncate_text(&asset.name, (width - 20.0) / 14.0),
        FontId::new(14.0, FontKind::Strong.family()),
        palette.text,
    );
    painter.text(
        egui::pos2(rect.left() + 10.0, preview.bottom() + 36.0),
        Align2::LEFT_TOP,
        truncate_text(&asset.group_name, (width - 20.0) / 12.0),
        FontId::proportional(12.0),
        palette.muted,
    );
    painter.text(
        egui::pos2(rect.left() + 10.0, preview.bottom() + 58.0),
        Align2::LEFT_TOP,
        truncate_text(
            asset
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("原位图片"),
            (width - 20.0) / 11.0,
        ),
        FontId::proportional(11.0),
        palette.faint,
    );
    if asset.favorite {
        painter.circle_filled(
            egui::pos2(rect.right() - 18.0, rect.top() + 20.0),
            4.0,
            palette.warning,
        );
    }
    response.on_hover_text(format!(
        "{}\n{}\n{}\n单击编辑分类",
        asset.name,
        asset.group_name,
        asset.path.display()
    ))
}

fn effect_card(
    ui: &mut egui::Ui,
    effect: &Effect,
    thumbnail: Option<&TextureHandle>,
    palette: Palette,
    width: f32,
    background: StageBackground,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 232.0), Sense::click());
    let painter = ui.painter_at(rect);
    let hovered = hover_progress(ui, response.hovered(), ("effect-card", effect.id));
    paint_glass_card(&painter, rect, 18.0, palette, hovered, response.has_focus());
    let preview = egui::Rect::from_min_size(
        rect.min + Vec2::new(8.0, 8.0),
        Vec2::new(width - 16.0, 136.0),
    );
    paint_stage_backdrop(&painter, preview, 10.0, background, palette);
    if let Some(texture) = thumbnail {
        let base = texture.size_vec2();
        let scale = fit_scale(base, preview.size() * 0.9);
        let image_rect = egui::Rect::from_center_size(preview.center(), base * scale);
        painter.image(
            texture.id(),
            image_rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        painter.text(
            preview.center(),
            Align2::CENTER_CENTER,
            "载入预览",
            FontId::proportional(12.0),
            palette.faint,
        );
    }
    let badge_text = category_badge_label(effect);
    let badge_rect = egui::Rect::from_min_size(
        preview.min + Vec2::new(6.0, 6.0),
        Vec2::new(
            if badge_text.chars().count() > 3 {
                70.0
            } else {
                40.0
            },
            20.0,
        ),
    );
    painter.rect_filled(badge_rect, 8.0, palette.canvas_glass);
    painter.text(
        badge_rect.center(),
        Align2::CENTER_CENTER,
        badge_text,
        FontId::proportional(11.0),
        palette.muted,
    );
    let title_y = preview.bottom() + 10.0;
    let title = truncate_text(&effect.name, (width - 20.0) / 14.0);
    painter.text(
        egui::pos2(rect.left() + 10.0, title_y),
        Align2::LEFT_TOP,
        title,
        FontId::new(14.0, FontKind::Strong.family()),
        palette.text,
    );
    painter.text(
        egui::pos2(rect.left() + 10.0, title_y + 28.0),
        Align2::LEFT_TOP,
        format!("{} 帧 · {} fps", effect.frame_count, format_fps(effect.fps)),
        FontId::proportional(12.0),
        palette.muted,
    );
    painter.text(
        egui::pos2(rect.left() + 10.0, title_y + 50.0),
        Align2::LEFT_TOP,
        format!(
            "{} × {} · {}",
            effect.width,
            effect.height,
            effect.format.to_uppercase()
        ),
        FontId::proportional(11.0),
        palette.faint,
    );
    if effect.favorite {
        painter.circle_filled(
            egui::pos2(rect.right() - 18.0, rect.top() + 20.0),
            4.0,
            palette.warning,
        );
    }
    response.on_hover_text(format!(
        "{}\n{} 帧 · {} fps",
        effect.name,
        effect.frame_count,
        format_fps(effect.fps)
    ))
}

fn responsive_grid(available: f32, target_width: f32, gap: f32) -> (usize, f32) {
    let columns = ((available + gap) / (target_width + gap)).floor().max(1.0) as usize;
    let card_width = ((available - gap * columns.saturating_sub(1) as f32) / columns as f32)
        .max(target_width.min(available));
    (columns, card_width)
}

fn paint_checker(painter: &egui::Painter, rect: egui::Rect) {
    let cell = 12.0;
    let visible = rect.intersect(painter.clip_rect());
    if visible.width() <= 0.0 || visible.height() <= 0.0 {
        return;
    }
    let clipped = painter.with_clip_rect(visible);
    let light = Color32::from_rgb(78, 81, 84);
    let dark = Color32::from_rgb(61, 64, 67);
    clipped.rect_filled(visible, 0.0, light);
    // One mesh for every dark tile instead of hundreds of individual shape commands.
    let columns = (rect.width() / cell).ceil() as i64;
    let rows = (rect.height() / cell).ceil() as i64;
    let first_col = (((visible.min.x - rect.min.x) / cell).floor() as i64).clamp(0, columns);
    let last_col = (((visible.max.x - rect.min.x) / cell).ceil() as i64).clamp(0, columns);
    let first_row = (((visible.min.y - rect.min.y) / cell).floor() as i64).clamp(0, rows);
    let last_row = (((visible.max.y - rect.min.y) / cell).ceil() as i64).clamp(0, rows);
    let mut mesh = egui::Mesh::default();
    let mut has_tiles = false;
    for row in first_row..last_row {
        for col in first_col..last_col {
            if (row + col) % 2 == 0 {
                continue;
            }
            let min = rect.min + Vec2::new(col as f32 * cell, row as f32 * cell);
            let max = (min + Vec2::splat(cell)).min(rect.max);
            let base = mesh.vertices.len() as u32;
            mesh.colored_vertex(min, dark);
            mesh.colored_vertex(egui::pos2(max.x, min.y), dark);
            mesh.colored_vertex(max, dark);
            mesh.colored_vertex(egui::pos2(min.x, max.y), dark);
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base, base + 2, base + 3);
            has_tiles = true;
        }
    }
    if has_tiles {
        clipped.add(egui::Shape::mesh(mesh));
    }
}

fn fit_scale(image: Vec2, bounds: Vec2) -> f32 {
    if image.x <= 0.0 || image.y <= 0.0 {
        return 1.0;
    }
    (bounds.x / image.x).min(bounds.y / image.y).max(0.01)
}

fn fit_aspect(aspect: f32, bounds: Vec2) -> Vec2 {
    let aspect = aspect.max(0.01);
    if bounds.x / bounds.y > aspect {
        Vec2::new(bounds.y * aspect, bounds.y)
    } else {
        Vec2::new(bounds.x, bounds.x / aspect)
    }
}

/// Paints the stage backdrop chosen in Settings for previews and effect thumbnails.
fn paint_stage_backdrop(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    background: StageBackground,
    palette: Palette,
) {
    match background {
        StageBackground::Checker => {
            painter.rect_filled(
                rect,
                radius,
                if palette.dark {
                    Color32::from_rgb(78, 81, 84)
                } else {
                    Color32::from_rgb(210, 214, 220)
                },
            );
            paint_checker(painter, rect);
        }
        StageBackground::Dark => {
            painter.rect_filled(rect, radius, Color32::from_rgb(20, 22, 24));
        }
        StageBackground::Light => {
            painter.rect_filled(rect, radius, Color32::from_rgb(238, 238, 234));
        }
    }
}

// Fills the entire preview window like CSS `object-fit: cover`: aspect ratio is preserved and
// overflow is cropped from opposite edges instead of leaving black bars.
fn paint_cover_image(painter: &egui::Painter, texture: &TextureHandle, target: egui::Rect) {
    let image = texture.size_vec2();
    if image.x <= 0.0 || image.y <= 0.0 || target.width() <= 0.0 || target.height() <= 0.0 {
        return;
    }
    let image_aspect = image.x / image.y;
    let target_aspect = target.width() / target.height();
    let mut uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    if image_aspect > target_aspect {
        let visible_width = target_aspect / image_aspect;
        let margin = (1.0 - visible_width) * 0.5;
        uv.min.x = margin;
        uv.max.x = 1.0 - margin;
    } else if image_aspect < target_aspect {
        let visible_height = image_aspect / target_aspect;
        let margin = (1.0 - visible_height) * 0.5;
        uv.min.y = margin;
        uv.max.y = 1.0 - margin;
    }
    painter.image(texture.id(), target, uv, Color32::WHITE);
}

fn truncate_text(text: &str, max_units: f32) -> String {
    let max_chars = max_units.max(4.0) as usize;
    let count = text.chars().count();
    if count <= max_chars {
        text.to_string()
    } else {
        let mut value = text
            .chars()
            .take(max_chars.saturating_sub(1))
            .collect::<String>();
        value.push('…');
        value
    }
}

fn format_issue(issue: &GroupIssue) -> (String, bool) {
    match issue {
        GroupIssue::Missing(numbers) => {
            let preview = numbers
                .iter()
                .take(8)
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("、");
            let suffix = if numbers.len() > 8 { " 等" } else { "" };
            (format!("缺少帧号：{preview}{suffix}"), false)
        }
        GroupIssue::Duplicate(numbers) => (
            format!(
                "编号重复：{}；每个编号只能保留一张图片",
                numbers
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("、")
            ),
            true,
        ),
        GroupIssue::MixedFormats(formats) => (
            format!("格式混杂：{}；请移除或拆分图片", formats.join("、")),
            true,
        ),
        GroupIssue::MixedDimensions(dimensions) => (
            format!("尺寸混杂：{}；不会自动缩放或填边", dimensions.join("、")),
            true,
        ),
        GroupIssue::Unreadable(error) => (format!("无法读取：{error}"), true),
    }
}

fn clean_group_name(group: &ImportGroup) -> String {
    let name = group.name.trim();
    if name.is_empty() {
        "未命名特效".into()
    } else {
        name.chars().take(80).collect()
    }
}

fn split_tags(input: &str) -> Vec<String> {
    input
        .split(|ch: char| matches!(ch, ',' | '，' | ';' | '；' | '\n'))
        .map(|tag| tag.trim().to_string())
        .filter(|tag| !tag.is_empty())
        .collect()
}

fn format_fps(fps: f32) -> String {
    if (fps - fps.round()).abs() < 0.001 {
        format!("{fps:.0}")
    } else {
        format!("{fps:.1}")
    }
}

fn field_label(ui: &mut egui::Ui, text: &str, palette: Palette) {
    ui.label(RichText::new(text).color(palette.muted).size(12.0));
}

fn settings_section_header(ui: &mut egui::Ui, title: &str, description: &str, palette: Palette) {
    ui.label(
        RichText::new(title)
            .font(FontId::new(16.0, FontKind::Strong.family()))
            .color(palette.text),
    );
    ui.add_space(2.0);
    ui.label(RichText::new(description).color(palette.muted).size(12.0));
}

fn theme_card(
    ui: &mut egui::Ui,
    theme: ThemeKind,
    selected: bool,
    palette: Palette,
    width: f32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 124.0), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let painter = ui.painter_at(rect);
    let hovered = hover_progress(ui, response.hovered(), ("theme-card", theme.label()));
    paint_glass_card(&painter, rect, 18.0, palette, hovered, selected);

    let preview = Palette::new(theme);
    let swatch = egui::Rect::from_min_size(
        rect.min + Vec2::new(12.0, 12.0),
        Vec2::new((width - 24.0).max(0.0), 50.0),
    );
    painter.rect_filled(swatch, 10.0, preview.canvas);
    painter.rect_stroke(
        swatch.shrink(0.5),
        9.5,
        Stroke::new(1.0_f32, palette.glass_border),
        egui::StrokeKind::Inside,
    );
    let bar = egui::Rect::from_min_size(
        swatch.min + Vec2::new(8.0, 8.0),
        Vec2::new((swatch.width() - 16.0).max(0.0), 20.0),
    );
    painter.rect_filled(bar, 7.0, preview.shell_glass);
    let dot = egui::pos2(bar.left() + 9.0, bar.center().y);
    painter.circle_filled(dot, 4.0, preview.accent);
    painter.text(
        egui::pos2(dot.x + 9.0, dot.y),
        Align2::LEFT_CENTER,
        "Aa",
        FontId::new(11.0, FontKind::Strong.family()),
        preview.text,
    );
    let pill = egui::Rect::from_min_size(
        egui::pos2(bar.right() - 30.0, bar.center().y - 5.0),
        Vec2::new(22.0, 10.0),
    );
    painter.rect_filled(pill, 5.0, preview.accent.gamma_multiply(0.8));
    let card_rect = egui::Rect::from_min_size(
        swatch.min + Vec2::new(8.0, 32.0),
        Vec2::new((swatch.width() - 16.0).max(0.0), 10.0),
    );
    painter.rect_filled(card_rect, 5.0, preview.raised);
    let line_width = (card_rect.width() * 0.32).clamp(0.0, 36.0);
    painter.rect_filled(
        egui::Rect::from_min_size(
            card_rect.min + Vec2::new(6.0, 3.0),
            Vec2::new(line_width, 4.0),
        ),
        2.0,
        preview.accent,
    );

    let title_y = swatch.bottom() + 10.0;
    painter.text(
        egui::pos2(rect.left() + 16.0, title_y),
        Align2::LEFT_TOP,
        theme.label(),
        FontId::new(14.0, FontKind::Strong.family()),
        palette.text,
    );
    if selected {
        painter.text(
            egui::pos2(rect.right() - 16.0, title_y + 1.0),
            Align2::RIGHT_TOP,
            "当前",
            FontId::new(11.0, FontKind::Strong.family()),
            palette.accent,
        );
    }
    painter.text(
        egui::pos2(rect.left() + 16.0, title_y + 24.0),
        Align2::LEFT_TOP,
        truncate_text(theme.description(), (width - 32.0) / 12.0),
        FontId::proportional(11.0),
        palette.muted,
    );
    response.on_hover_text(format!(
        "切换到{}主题\n{}",
        theme.label(),
        theme.description()
    ))
}

fn setting_control_row(
    ui: &mut egui::Ui,
    palette: Palette,
    title: &str,
    description: &str,
    control: impl FnOnce(&mut egui::Ui) -> bool,
) -> bool {
    let mut changed = false;
    let width = ui.available_width();
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(width, 46.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.set_max_width((width - 160.0).max(120.0));
                    ui.label(RichText::new(title).color(palette.text).size(13.0));
                    ui.label(RichText::new(description).color(palette.muted).size(11.0));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if control(ui) {
                        changed = true;
                    }
                });
            },
        );
    });
    changed
}

fn setting_toggle_row(
    ui: &mut egui::Ui,
    palette: Palette,
    id_source: impl std::hash::Hash,
    title: &str,
    description: &str,
    value: &mut bool,
) -> bool {
    setting_control_row(ui, palette, title, description, |ui| {
        toggle_switch(ui, palette, value, id_source)
    })
}

fn toggle_switch(
    ui: &mut egui::Ui,
    palette: Palette,
    value: &mut bool,
    id_source: impl std::hash::Hash,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(44.0, 24.0), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let progress = ui.ctx().animate_bool_with_time(
        ui.id().with(("toggle", id_source)),
        *value,
        motion_time(ui.ctx(), 0.18),
    );
    let painter = ui.painter_at(rect);
    let track = palette.raised.lerp_to_gamma(palette.accent, progress);
    painter.rect_filled(rect, rect.height() * 0.5, track);
    painter.rect_stroke(
        rect.shrink(0.5),
        (rect.height() * 0.5 - 0.5).max(0.0),
        Stroke::new(1.0_f32, palette.glass_border),
        egui::StrokeKind::Inside,
    );
    let knob_x = egui::lerp((rect.left() + 12.0)..=(rect.right() - 12.0), progress);
    let knob_center = egui::pos2(knob_x, rect.center().y);
    painter.circle_filled(
        knob_center + Vec2::new(0.0, 1.0),
        8.0,
        palette.shadow.gamma_multiply(0.55),
    );
    painter.circle_filled(
        knob_center,
        8.0,
        palette.text.lerp_to_gamma(palette.on_accent, progress),
    );
    if response.clicked() {
        *value = !*value;
        true
    } else {
        false
    }
}

fn storage_usage_bar(ui: &mut egui::Ui, usage: StorageUsage, palette: Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 10.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 5.0, palette.raised);
    let total = usage.total_bytes();
    if total == 0 {
        return;
    }
    let inner = rect.shrink(1.5);
    let parts = [
        (usage.blob_bytes, palette.accent),
        (usage.variant_bytes, palette.success),
        (usage.cache_bytes, palette.warning),
        (usage.database_bytes, palette.muted),
    ];
    let clipped = painter.with_clip_rect(inner);
    let mut x = inner.left();
    for (bytes, color) in parts {
        if bytes == 0 {
            continue;
        }
        let width = inner.width() * bytes as f32 / total as f32;
        let segment = egui::Rect::from_min_size(
            egui::pos2(x, inner.top()),
            Vec2::new(width.max(1.0), inner.height()),
        );
        clipped.rect_filled(segment, 0.0, color);
        x += width;
    }
    painter.rect_stroke(
        rect.shrink(0.5),
        4.5,
        Stroke::new(1.0_f32, palette.glass_border),
        egui::StrokeKind::Inside,
    );
}

fn storage_row(ui: &mut egui::Ui, palette: Palette, label: &str, bytes: u64, swatch: Color32) {
    let width = ui.available_width();
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(width, 22.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
                ui.painter().rect_filled(dot_rect, 3.0, swatch);
                ui.label(RichText::new(label).color(palette.muted).size(12.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format_bytes(bytes))
                            .color(palette.text)
                            .size(12.0),
                    );
                });
            },
        );
    });
}

fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    let value = bytes as f64;
    if value < KIB {
        format!("{bytes} B")
    } else if value < KIB * KIB {
        format!("{:.1} KB", value / KIB)
    } else if value < KIB * KIB * KIB {
        format!("{:.1} MB", value / (KIB * KIB))
    } else {
        format!("{:.2} GB", value / (KIB * KIB * KIB))
    }
}

fn default_library_path() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE")?;
    Some(
        PathBuf::from(home)
            .join("Documents")
            .join("SequenceFX素材库"),
    )
}
