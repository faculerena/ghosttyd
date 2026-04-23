use std::sync::Arc;

use axum::{
    extract::{
        ws::{WebSocketUpgrade, WebSocket},
        Query, State,
    },
    response::{Html, IntoResponse, Response},
    routing::get,
    Router,
};
use serde::Deserialize;
use tower_http::services::ServeDir;

use crate::session::{handle, SessionConfig};

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<SessionConfig>,
    pub dist_dir: Option<String>,
    /// CSS pixel width/height per cell in the parent terminal (0 if unknown).
    pub parent_cell_px: (u16, u16),
}

#[derive(Deserialize)]
struct WsParams {
    cols: Option<u16>,
    rows: Option<u16>,
}

pub fn router(state: AppState) -> Router {
    let base = Router::new()
        .route("/ws", get(ws_handler))
        .route("/config", get(config_handler))
        .with_state(state.clone());

    if let Some(ref dir) = state.dist_dir {
        base.fallback_service(ServeDir::new(dir))
    } else {
        base.route("/", get(inline_html))
    }
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    Query(params): Query<WsParams>,
    State(state): State<AppState>,
) -> Response {
    let cols = params.cols.unwrap_or(80);
    let rows = params.rows.unwrap_or(24);

    let config = Arc::new(SessionConfig {
        command: state.config.command.clone(),
        command_args: state.config.command_args.clone(),
        initial_cols: cols,
        initial_rows: rows,
    });

    ws.on_upgrade(move |socket: WebSocket| handle(socket, config))
}

async fn config_handler(State(state): State<AppState>) -> impl IntoResponse {
    let (cw, ch) = state.parent_cell_px;
    axum::Json(serde_json::json!({ "cellPxW": cw, "cellPxH": ch }))
}

async fn inline_html() -> impl IntoResponse {
    Html(include_str!("inline.html"))
}
