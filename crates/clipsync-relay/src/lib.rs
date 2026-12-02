pub mod config;
pub mod metrics;
pub mod pair_handler;
pub mod state;
pub mod ws_handler;

use std::sync::Arc;

use axum::{extract::State, routing::get, Json, Router};
use serde_json::json;

use crate::{
    pair_handler::pair_upgrade_handler, state::RelayState, ws_handler::ws_upgrade_handler,
};

pub fn build_router(state: Arc<RelayState>) -> Router {
    Router::new()
        .route("/ws", get(ws_upgrade_handler))
        .route("/pair", get(pair_upgrade_handler))
        .route("/healthz", get(healthz_handler))
        .route("/metrics", get(metrics_handler))
        .with_state(state)
}

async fn healthz_handler(State(state): State<Arc<RelayState>>) -> Json<serde_json::Value> {
    Json(json!({
        "status": "ok",
        "rooms": state.rooms.len(),
        "connections": state.metrics.active_connections.get(),
    }))
}

async fn metrics_handler(State(state): State<Arc<RelayState>>) -> String {
    state.metrics.render()
}
