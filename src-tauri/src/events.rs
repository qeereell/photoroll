use super::AppState;
use tauri::State;
#[tauri::command]
pub async fn event_list(state:State<'_,AppState>)->Result<Vec<photobase_core::events::Event>,String>{let db=state.database.clone();tauri::async_runtime::spawn_blocking(move||photobase_core::events::list(&db).map_err(|e|e.to_string())).await.map_err(|e|e.to_string())?}
#[tauri::command]
pub async fn event_photos(state:State<'_,AppState>,id:i64,offset:u32,limit:u32)->Result<Vec<photobase_core::events::EventPhoto>,String>{let db=state.database.clone();tauri::async_runtime::spawn_blocking(move||photobase_core::events::photos(&db,id,offset,limit).map_err(|e|e.to_string())).await.map_err(|e|e.to_string())?}
#[tauri::command]
pub async fn event_change(state:State<'_,AppState>,action:String,id:Option<i64>,name:Option<String>,cover:Option<i64>,ids:Option<Vec<i64>>,photo:Option<i64>)->Result<Option<photobase_core::events::Event>,String>{let db=state.database.clone();tauri::async_runtime::spawn_blocking(move||photobase_core::events::change(&db,&action,id,name,cover,ids.unwrap_or_default(),photo).map_err(|e|e.to_string())).await.map_err(|e|e.to_string())?}
