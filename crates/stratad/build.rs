//! Generate the local status RPC from the checked-in Strata descriptor.

use prost::Message;
use prost_types::FileDescriptorSet;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut descriptor = FileDescriptorSet::decode(strata_contracts::STRATA_DESCRIPTOR)?;
    for file in &mut descriptor.file {
        file.service
            .retain(|service| service.name() == "NodeAdminService");
        for service in &mut file.service {
            service
                .method
                .retain(|method| method.name() == "GetNodeStatus");
        }
    }
    tonic_prost_build::configure()
        .build_client(false)
        .compile_fds(descriptor)?;
    Ok(())
}
