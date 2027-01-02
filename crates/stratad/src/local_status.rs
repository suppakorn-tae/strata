//! Serve the daemon's RPCs on the root-only local Unix socket.

use strata_store::NodeStore;
use stratad::{
    SystemClock,
    store_service::LocalStoreService,
    wire::{
        GetNodeStatusRequest, NodeStatusReport,
        bootstrap_service_server::{BootstrapService, BootstrapServiceServer},
        cluster_service_server::{ClusterService, ClusterServiceServer},
        node_admin_service_server::{NodeAdminService, NodeAdminServiceServer},
        store_service_server::StoreServiceServer,
    },
};
use tokio::{net::UnixListener, sync::Mutex};
use tokio_stream::wrappers::UnixListenerStream;
use tonic::{
    Request, Response, Status,
    service::{Interceptor, Routes},
    transport::{Server, server::UdsConnectInfo},
};

use crate::{bootstrap_service::LocalBootstrapService, join_token_service::LocalJoinTokenService};

struct LocalStatus(Mutex<NodeStore>);

#[tonic::async_trait]
impl NodeAdminService for LocalStatus {
    async fn get_node_status(
        &self,
        _request: Request<GetNodeStatusRequest>,
    ) -> Result<Response<NodeStatusReport>, Status> {
        let snapshot = self.0.lock().await.snapshot().await.map_err(|error| {
            eprintln!("stratad: read local node status: {error}");
            Status::unavailable("local node store is unavailable")
        })?;
        let mut report = NodeStatusReport {
            strata_version: env!("CARGO_PKG_VERSION").to_owned(),
            ..Default::default()
        };
        if let Some(identity) = snapshot.identity {
            report.node_id = identity.node_id;
            report.name = identity.name;
            report.cluster_id = identity.cluster_id;
        }
        Ok(Response::new(report))
    }
}

pub(crate) async fn serve(
    listener: UnixListener,
    store: NodeStore,
    proposals: LocalStoreService,
    bootstrap: LocalBootstrapService<SystemClock>,
    join_tokens: LocalJoinTokenService<SystemClock>,
) -> Result<(), tonic::transport::Error> {
    let local = routes(store, proposals, |request| {
        require_root(request, "local Nephos proposals require a root peer")
    });
    Server::builder()
        .add_routes(membership_routes(
            local,
            bootstrap,
            join_tokens,
            require_root,
        ))
        .serve_with_incoming(UnixListenerStream::new(listener))
        .await
}

pub(crate) fn membership_routes(
    local: Routes,
    bootstrap: impl BootstrapService,
    join_tokens: impl ClusterService,
    authorize: fn(Request<()>, &'static str) -> Result<Request<()>, Status>,
) -> Routes {
    local
        .add_service(BootstrapServiceServer::with_interceptor(
            bootstrap,
            move |request| authorize(request, "local cluster initialization requires a root peer"),
        ))
        .add_service(ClusterServiceServer::with_interceptor(
            join_tokens,
            move |request| authorize(request, "local join token issuance requires a root peer"),
        ))
}

pub(crate) fn routes(
    store: NodeStore,
    proposals: LocalStoreService,
    authorize_proposal: impl Interceptor + Clone + Send + Sync + 'static,
) -> Routes {
    Routes::new(NodeAdminServiceServer::with_interceptor(
        LocalStatus(Mutex::new(store)),
        |request| require_root(request, "local node status requires a root peer"),
    ))
    .add_service(StoreServiceServer::with_interceptor(
        proposals,
        authorize_proposal,
    ))
}

#[allow(clippy::result_large_err)]
fn require_root(request: Request<()>, message: &'static str) -> Result<Request<()>, Status> {
    let uid = request
        .extensions()
        .get::<UdsConnectInfo>()
        .and_then(|info| info.peer_cred)
        .map(|cred| cred.uid());
    if uid == Some(0) {
        Ok(request)
    } else {
        Err(Status::permission_denied(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fresh_store_can_report_local_status() {
        let dir = tempfile::tempdir().unwrap();
        let store = NodeStore::open(&dir.path().join("node.db")).await.unwrap();
        let status = LocalStatus(Mutex::new(store));
        let report = status
            .get_node_status(Request::new(GetNodeStatusRequest {}))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(report.strata_version, env!("CARGO_PKG_VERSION"));
        assert!(report.node_id.is_empty());
    }
}
