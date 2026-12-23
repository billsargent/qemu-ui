//! Resource samples for sparklines (plan.md §18). Live updates arrive as
//! `stats` events on `/events`; these routes give the history so far.

use std::sync::Arc;

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use qemu_ui_core::stats::VmStats;

use crate::api::{ApiError, ApiResult, App};

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/stats", get(all))
        .route("/vms/{id}/stats", get(one))
}

async fn all(State(app): State<Arc<App>>) -> Json<Vec<VmStats>> {
    Json(app.supervisor.all_stats())
}

async fn one(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> ApiResult<VmStats> {
    match app.supervisor.store.get_vm(&id) {
        Ok(Some(_)) => Ok(Json(app.supervisor.vm_stats(&id))),
        Ok(None) => Err(ApiError(StatusCode::NOT_FOUND, "no such VM".into())),
        Err(e) => Err(ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("{e:#}"),
        )),
    }
}
