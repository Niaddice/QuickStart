use crate::models::AppData;
use std::fs;
use std::path::{Path, PathBuf};

pub fn config_file_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("config.json")
}

pub fn icons_dir_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("icons")
}

pub fn ensure_dirs(app_data_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(icons_dir_path(app_data_dir)).map_err(|e| e.to_string())
}

pub fn load_data(app_data_dir: &Path) -> AppData {
    let path = config_file_path(app_data_dir);
    let Ok(content) = fs::read_to_string(&path) else {
        return AppData::default();
    };
    let mut data: AppData = serde_json::from_str(&content).unwrap_or_default();
    data.settings.clamp();
    data
}

pub fn save_data(app_data_dir: &Path, data: &AppData) -> Result<(), String> {
    ensure_dirs(app_data_dir)?;
    let path = config_file_path(app_data_dir);
    let tmp_path = app_data_dir.join("config.json.tmp");
    let json = serde_json::to_string_pretty(data).map_err(|e| e.to_string())?;
    fs::write(&tmp_path, json).map_err(|e| e.to_string())?;
    fs::rename(&tmp_path, &path).map_err(|e| e.to_string())?;
    Ok(())
}
