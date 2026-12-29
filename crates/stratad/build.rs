//! Generate the served local RPCs from the checked-in Strata descriptor.

use prost::Message;
use prost_types::FileDescriptorSet;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut descriptor = FileDescriptorSet::decode(strata_contracts::STRATA_DESCRIPTOR)?;
    for file in &mut descriptor.file {
        file.service
            .retain(|service| matches!(service.name(), "NodeAdminService" | "StoreService"));
        for service in &mut file.service {
            let method = if service.name() == "NodeAdminService" {
                "GetNodeStatus"
            } else {
                "Propose"
            };
            service.method.retain(|entry| entry.name() == method);
        }
    }
    tonic_prost_build::configure()
        .build_client(false)
        .compile_fds(descriptor)?;
    Ok(())
}
