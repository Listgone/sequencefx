//! Local-only bridge used by the Animate CEP panel.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sequencefx_core::{
    BridgeRequest, BridgeResponse, CharacterVariant, Effect, EffectSummary, Library,
};

static LAST_ACTIVITY_MS: AtomicU64 = AtomicU64::new(0);

/// Milliseconds since the Unix epoch of the last request received from the Animate panel,
/// or 0 when the panel has not contacted this process yet.
pub fn last_activity_ms() -> u64 {
    LAST_ACTIVITY_MS.load(Ordering::Relaxed)
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// The panel re-lists the library every few seconds; thumbnails are content-addressed and
/// rarely change, so keep their base64 payloads in process memory.
struct ThumbnailCaches {
    effects: HashMap<(String, u32), String>,
    variants: HashMap<(i64, i64, i64), String>,
}

const THUMBNAIL_CACHE_LIMIT: usize = 256;

fn thumbnail_caches() -> &'static Mutex<ThumbnailCaches> {
    static CACHES: OnceLock<Mutex<ThumbnailCaches>> = OnceLock::new();
    CACHES.get_or_init(|| {
        Mutex::new(ThumbnailCaches {
            effects: HashMap::new(),
            variants: HashMap::new(),
        })
    })
}

fn effect_thumbnail(library: &Library, effect: &Effect) -> Option<String> {
    let key = (effect.content_hash.clone(), 256u32);
    if let Ok(cache) = thumbnail_caches().lock() {
        if let Some(value) = cache.effects.get(&key) {
            return Some(value.clone());
        }
    }
    let value = library.effect_thumbnail_data_url(effect, 256).ok()?;
    if let Ok(mut cache) = thumbnail_caches().lock() {
        if cache.effects.len() >= THUMBNAIL_CACHE_LIMIT {
            cache.effects.clear();
        }
        cache.effects.insert(key, value.clone());
    }
    Some(value)
}

fn variant_thumbnail(library: &Library, variant: &CharacterVariant) -> Option<String> {
    let key = (variant.id, variant.updated_at, variant.output_modified_at);
    if let Ok(cache) = thumbnail_caches().lock() {
        if let Some(value) = cache.variants.get(&key) {
            return Some(value.clone());
        }
    }
    let value = library.variant_thumbnail_data_url(variant.id).ok()?;
    if let Ok(mut cache) = thumbnail_caches().lock() {
        if cache.variants.len() >= THUMBNAIL_CACHE_LIMIT {
            cache.variants.clear();
        }
        cache.variants.insert(key, value.clone());
    }
    Some(value)
}

#[cfg(windows)]
pub fn start_bridge(library_root: Arc<RwLock<Option<PathBuf>>>) {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, GetLastError, HANDLE};
    use windows_sys::Win32::Storage::FileSystem::{PIPE_ACCESS_DUPLEX, ReadFile, WriteFile};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    const PIPE_NAME: &str = r"\\.\pipe\SequenceFX.v1";
    let wide_name = PIPE_NAME
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<u16>>();

    thread::Builder::new()
        .name("sequencefx-animate-bridge".into())
        .spawn(move || unsafe {
            loop {
                let handle = CreateNamedPipeW(
                    wide_name.as_ptr(),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    64 * 1024,
                    64 * 1024,
                    0,
                    null(),
                );
                if handle.is_null() || handle == -1isize as HANDLE {
                    thread::sleep(Duration::from_millis(500));
                    continue;
                }
                let connected = ConnectNamedPipe(handle, null_mut()) != 0
                    || GetLastError() == ERROR_PIPE_CONNECTED;
                if connected {
                    serve_connection(handle, &library_root);
                }
                DisconnectNamedPipe(handle);
                CloseHandle(handle);
            }

            unsafe fn serve_connection(
                handle: HANDLE,
                library_root: &Arc<RwLock<Option<PathBuf>>>,
            ) {
                let mut pending = Vec::<u8>::new();
                let mut buffer = [0u8; 8192];
                'connection: loop {
                    let mut read = 0u32;
                    let ok = unsafe {
                        ReadFile(
                            handle,
                            buffer.as_mut_ptr(),
                            buffer.len() as u32,
                            &mut read,
                            null_mut(),
                        )
                    };
                    if ok == 0 || read == 0 {
                        break;
                    }
                    pending.extend_from_slice(&buffer[..read as usize]);
                    while let Some(position) = pending.iter().position(|byte| *byte == b'\n') {
                        let line = pending.drain(..=position).collect::<Vec<_>>();
                        if line.len() > 64 * 1024 {
                            break 'connection;
                        }
                        let response = match serde_json::from_slice::<BridgeRequest>(
                            &line[..line.len() - 1],
                        ) {
                            Ok(request) => handle_request(request, library_root),
                            Err(error) => BridgeResponse {
                                v: 1,
                                id: "invalid".into(),
                                ok: false,
                                error: Some(format!("请求格式无效：{error}")),
                                effects: None,
                                materialized: None,
                                release_path: None,
                                animate_task: None,
                                variants: None,
                                variant_thumbnails: None,
                            },
                        };
                        let mut payload = serde_json::to_vec(&response).unwrap_or_default();
                        payload.push(b'\n');
                        let mut offset = 0usize;
                        while offset < payload.len() {
                            let mut written = 0u32;
                            let write_ok = unsafe {
                                WriteFile(
                                    handle,
                                    payload[offset..].as_ptr(),
                                    (payload.len() - offset) as u32,
                                    &mut written,
                                    null_mut(),
                                )
                            };
                            if write_ok == 0 || written == 0 {
                                break 'connection;
                            }
                            offset += written as usize;
                        }
                    }
                    if pending.len() > 64 * 1024 {
                        break;
                    }
                }
            }
        })
        .expect("Animate bridge thread");
}

fn handle_request(
    request: BridgeRequest,
    library_root: &Arc<RwLock<Option<PathBuf>>>,
) -> BridgeResponse {
    let mut response = BridgeResponse {
        v: 1,
        id: request.id.clone(),
        ok: false,
        error: None,
        effects: None,
        materialized: None,
        release_path: None,
        animate_task: None,
        variants: None,
        variant_thumbnails: None,
    };
    if request.v != 1 {
        response.error = Some("接口版本不匹配，请同时更新桌面程序与 Animate 面板。".into());
        return response;
    }
    LAST_ACTIVITY_MS.store(now_epoch_ms(), Ordering::Relaxed);
    if request.method == "ping" {
        response.ok = true;
        return response;
    }
    let root = library_root.read().ok().and_then(|value| value.clone());
    let Some(root) = root else {
        response.error = Some("尚未打开素材库。".into());
        return response;
    };
    let library = match Library::open(root) {
        Ok(library) => library,
        Err(error) => {
            response.error = Some(error.to_string());
            return response;
        }
    };
    let result = match request.method.as_str() {
        "list" => library
            .list_active()
            .map_err(|error| error.to_string())
            .map(|effects| {
                let query = request.query.unwrap_or_default().trim().to_lowercase();
                response.effects = Some(
                    effects
                        .iter()
                        .filter(|effect| {
                            query.is_empty()
                                || effect.name.to_lowercase().contains(&query)
                                || effect
                                    .tags
                                    .iter()
                                    .any(|tag| tag.to_lowercase().contains(&query))
                        })
                        .map(|effect| {
                            let mut summary = EffectSummary::from(effect);
                            summary.thumbnail = effect_thumbnail(&library, effect);
                            summary
                        })
                        .collect(),
                );
                let variants = library
                    .list_character_variants()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|variant| {
                        variant.preview_status == "ready"
                            && variant.output_path.is_file()
                            && (query.is_empty()
                                || [
                                    variant.name.as_str(),
                                    variant.character_name.as_str(),
                                    variant.action_name.as_str(),
                                    variant.expression_name.as_str(),
                                ]
                                .iter()
                                .any(|value| value.to_lowercase().contains(&query)))
                    })
                    .collect::<Vec<_>>();
                response.variant_thumbnails = Some(
                    variants
                        .iter()
                        .filter_map(|variant| {
                            variant_thumbnail(&library, variant)
                                .map(|thumbnail| (variant.id, thumbnail))
                        })
                        .collect(),
                );
                response.variants = Some(variants);
                ()
            }),
        "materialize" => request
            .effect_id
            .ok_or_else(|| "缺少特效编号。".to_string())
            .and_then(|id| {
                library
                    .materialize_for_animate(id)
                    .map_err(|error| error.to_string())
            })
            .map(|materialized| response.materialized = Some(materialized)),
        "release" => match (request.effect_id, request.content_hash) {
            (Some(id), Some(hash)) => library
                .release_materialized(id, &hash)
                .map_err(|error| error.to_string())
                .map(|_| response.release_path = Some("released".into())),
            _ => Err("缺少释放所需的信息。".into()),
        },
        "agent_poll" => library
            .claim_next_animate_task()
            .map_err(|error| error.to_string())
            .map(|task| response.animate_task = task),
        "agent_complete" => match (request.task_id, request.task_ok) {
            (Some(task_id), Some(success)) => library
                .complete_animate_task(
                    task_id,
                    success,
                    request.task_error.as_deref().unwrap_or_default(),
                )
                .map_err(|error| error.to_string())
                .map(|_| response.release_path = Some("completed".into())),
            _ => Err("缺少代理任务结果。".into()),
        },
        _ => Err("未知方法。".into()),
    };
    match result {
        Ok(()) => response.ok = true,
        Err(error) => response.error = Some(error),
    }
    response
}
