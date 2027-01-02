//! Generate the daemon RPCs from the checked-in Strata descriptor.

use prost::Message;
use prost_types::FileDescriptorSet;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut descriptor = FileDescriptorSet::decode(strata_contracts::STRATA_DESCRIPTOR)?;
    for file in &mut descriptor.file {
        file.service.retain_mut(|service| {
            let methods: &[&str] = match service.name() {
                "NodeAdminService" => &["GetNodeStatus"],
                "StoreService" => &["Propose", "GetState", "WaitApplied"],
                "BootstrapService" => &["Init"],
                "ClusterService" => &["CreateJoinToken"],
                "JoinService" => &["Join"],
                "PeerService" => &["CheckPeerAccess"],
                _ => return false,
            };
            service
                .method
                .retain(|entry| methods.contains(&entry.name()));
            true
        });
    }
    tonic_prost_build::configure()
        .build_client(false)
        .compile_fds(descriptor)?;
    Ok(())
}
