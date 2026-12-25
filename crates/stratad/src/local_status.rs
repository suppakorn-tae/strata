//! Serve the root-only node status probe on the local Unix socket.

use strata_store::NodeStore;
use tokio::{net::UnixListener, sync::Mutex};
use tokio_stream::wrappers::UnixListenerStream;
use tonic::{
    Request, Response, Status,
    transport::{Server, server::UdsConnectInfo},
};

use self::wire::{
    GetNodeStatusRequest, NodeStatusReport,
    node_admin_service_server::{NodeAdminService, NodeAdminServiceServer},
};

#[allow(dead_code, clippy::large_enum_variant)]
mod wire {
    tonic::include_proto!("strata.v1");
}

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
) -> Result<(), tonic::transport::Error> {
    let service = NodeAdminServiceServer::new(LocalStatus(Mutex::new(store)));
    let service =
        tonic::service::interceptor::InterceptedService::new(service, |request: Request<()>| {
            let uid = request
                .extensions()
                .get::<UdsConnectInfo>()
                .and_then(|info| info.peer_cred)
                .map(|cred| cred.uid());
            if uid == Some(0) {
                Ok(request)
            } else {
                Err(Status::permission_denied(
                    "local node status requires a root peer",
                ))
            }
        });
    Server::builder()
        .add_service(service)
        .serve_with_incoming(UnixListenerStream::new(listener))
        .await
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
