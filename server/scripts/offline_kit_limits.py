"""Size limits for newly assembled coordinator kits and CI signing handoffs."""

MIB = 1024 * 1024
MAX_KIT_BYTES = 128 * MIB


def check_kit_size(size):
    if not 0 < size <= MAX_KIT_BYTES:
        raise ValueError(f"Expected a server kit between 1 byte and {MAX_KIT_BYTES // MIB} MiB")
