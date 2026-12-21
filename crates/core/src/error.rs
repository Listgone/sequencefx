use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("文件系统错误：{0}")]
    Io(#[from] std::io::Error),
    #[error("素材库数据库错误：{0}")]
    Database(#[from] rusqlite::Error),
    #[error("序列化错误：{0}")]
    Json(#[from] serde_json::Error),
    #[error("不是受支持的静态帧图片：{0}")]
    Unsupported(String),
    #[error("图片解码失败：{0}")]
    Image(String),
    #[error("导入内容无效：{0}")]
    InvalidImport(String),
    #[error("素材库中不存在该特效。")]
    EffectNotFound,
    #[error("无法安全处理路径：{}", .0.display())]
    UnsafePath(PathBuf),
    #[error("素材库格式版本不受支持：{0}")]
    Schema(String),
    #[error("FLA 工程解析失败：{0}")]
    Fla(String),
}

pub type Result<T> = std::result::Result<T, CoreError>;
