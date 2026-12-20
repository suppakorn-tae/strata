"""Check the public Strata v1 surface used by the consumer and producer."""


def surface(files):
    """Track field identity, oneof membership, reservations, enums and RPC shape."""
    entries = {}

    def walk(scope, parent):
        for enum in parent.enum_type:
            name = f"{scope}.{enum.name}"
            entries[name] = "enum"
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


def compatible(old, new):
    current = surface(new)
    changed = [key for key, value in surface(old).items() if current.get(key) != value]
    if changed:
        raise ValueError(f"Incompatible Strata v1 changes: {changed}")
