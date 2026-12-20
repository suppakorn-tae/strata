"""Check the public Strata v1 surface used by the consumer and producer."""

from graphlib import TopologicalSorter
import hashlib

from google.protobuf.descriptor_pool import DescriptorPool


def resolve(files):
    """Load a self-contained descriptor in import order, without ambient descriptors."""
    by_name = {f.name: f for f in files.file}
    if len(by_name) != len(files.file):
        raise ValueError("Duplicate descriptor filename")
    pool = DescriptorPool()
    for name in TopologicalSorter({k: f.dependency for k, f in by_name.items()}).static_order():
        if name not in by_name:
            raise ValueError(f"Missing descriptor import: {name}")
        try:
            pool.AddSerializedFile(by_name[name].SerializeToString())
        except (TypeError, ValueError) as exc:
            raise ValueError(f"Invalid descriptor {name}: {exc}") from exc
    return pool


def surface(files):
    """Track field identity, oneof membership, reservations, enums and RPC shape."""
    resolve(files)
    entries = {}

    def walk(scope, parent):
        for enum in parent.enum_type:
            name = f"{scope}.{enum.name}"
            entries[name] = "enum"
            for reserved in enum.reserved_name:
                entries[f"{name} reserved {reserved}"] = True
            for item in enum.value:
                entries[f"{name}.{item.name}"] = item.number
        messages = parent.nested_type if hasattr(parent, "nested_type") else parent.message_type
        for message in messages:
            name = f"{scope}.{message.name}"
            entries[name] = ("message", message.options.map_entry)
            for field in message.field:
                oneof = message.oneof_decl[field.oneof_index].name if field.HasField("oneof_index") else None
                entries[f"{name}.{field.name}"] = (
                    field.number, field.type, field.type_name, field.label, field.json_name,
                    oneof, field.proto3_optional,
                )
            for interval in message.reserved_range:
                entries[f"{name} reserved {interval.start}:{interval.end}"] = True
            for reserved in message.reserved_name:
                entries[f"{name} reserved {reserved}"] = True
            walk(name, message)

    for file in files.file:
        if not file.name.startswith("strata/"):
            continue
        if file.package != "strata.v1" or file.syntax != "proto3":
            raise ValueError(file.name)
        entries[file.name] = (file.package, file.options.go_package)
        walk(file.package, file)
        for service in file.service:
            for rpc in service.method:
                entries[f"{file.package}.{service.name}.{rpc.name}"] = (
                    rpc.input_type, rpc.output_type, rpc.client_streaming, rpc.server_streaming,
                )
    if not entries:
        raise ValueError("Empty Strata contract")
    return entries


# Only the original unpublished bootstrap used Nephos product names.
# Normalize that baseline before comparing every field, including nested map types.
BOOTSTRAP = "3e8113f4ea9f78c0509b888decf313ea3f7a8d028a8514a93c2a52004a06b814"


def renamed_bootstrap(files):
    baseline = type(files)()
    baseline.CopyFrom(files)
    common = next(f for f in baseline.file if f.name == "strata/v1/common.proto")
    kinds = next(e for e in common.enum_type if e.name == "WorkloadKind")
    messages = {m.name: m for m in common.message_type}
    workload = messages["WorkloadSpec"]
    for old, new in (("orb", "vm"), ("spark", "microvm"), ("cube", "container")):
        value = next(v for v in kinds.value if v.name == "WORKLOAD_KIND_" + old.upper())
        kinds.reserved_name.append(value.name)
        value.name = "WORKLOAD_KIND_" + new.upper()
        workload.reserved_name.append(old)
        field = next(f for f in workload.field if f.name == old)
        field.name = field.json_name = new
        runtime = messages[old.title() + "Runtime"]
        original = field.type_name
        runtime.name = new.title() + "Runtime"
        field.type_name = ".strata.v1." + runtime.name
        for member in runtime.field:
            if member.type_name.startswith(original + "."):
                member.type_name = field.type_name + member.type_name[len(original):]
    return baseline


def compatible(old, new):
    current = surface(new)
    if old != new and hashlib.sha256(old.SerializeToString(deterministic=True)).hexdigest() == BOOTSTRAP:
        old = renamed_bootstrap(old)
    changed = [key for key, value in surface(old).items() if current.get(key) != value]
    if changed:
        raise ValueError(f"Incompatible Strata v1 changes: {changed}")
