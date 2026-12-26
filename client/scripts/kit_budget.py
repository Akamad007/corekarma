"""Bound complete client distributions before atomic publication."""
from contextlib import contextmanager
import os

from offline_image import new_kit


MAX_NATIVE_KIT_BYTES = 16 * 1024 * 1024
MAX_UNIVERSAL_DESKTOP_KIT_BYTES = 2 * MAX_NATIVE_KIT_BYTES


@contextmanager
def new_release_kit(path, max_bytes):
    with new_kit(path) as staged:
        yield staged
        staged.flush()
        if not 0 < os.fstat(staged.fileno()).st_size <= max_bytes:
            raise ValueError(f"Release kit must contain between 1 and {max_bytes:,} bytes.")
