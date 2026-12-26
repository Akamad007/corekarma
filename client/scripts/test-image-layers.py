#!/usr/bin/env python3
import gzip
import hashlib
import io
from pathlib import Path
import runpy
import tarfile
import unittest


layer_bytes = runpy.run_path(str(Path(__file__).with_name("check-image-layers.py")))["layer_bytes"]


def archive(entries):
    data = io.BytesIO()
    with tarfile.open(fileobj=data, mode="w") as tar:
        for path, content in entries:
            member = tarfile.TarInfo(path)
            member.size = len(content)
            tar.addfile(member, io.BytesIO(content))
    data.seek(0)
    return data


def sha(data):
    return hashlib.sha256(data).hexdigest()


class ImageLayers(unittest.TestCase):
    def test_hidden_file_counts_in_classic_and_compressed_oci_layers(self):
        base = archive([("temporary", bytes(16 * 1024))]).getvalue()
        upper = archive([(".wh.temporary", b""), ("app", b"runtime")]).getvalue()
        layers = [base, upper]
        diff_ids = ["sha256:" + sha(data) for data in layers]
        total = sum(map(len, layers))
        for compressed in [False, True]:
            with self.subTest(compressed=compressed):
                entries = []
                for data in reversed(layers):
                    if compressed:
                        blob = gzip.compress(data)
                        entries.append(("blobs/sha256/" + sha(blob), blob))
                    else:
                        entries.append((sha(data) + "/layer.tar", data))
                entries.append(("blobs/sha256/" + sha(b"{}"), b"{}"))
                self.assertEqual(layer_bytes(archive(entries), diff_ids, total), total)
                with self.assertRaisesRegex(ValueError, "image layers total"):
                    layer_bytes(archive(entries), diff_ids, total - 1)

    def test_substituted_layer_fails_identity_check(self):
        expected = archive([("app", b"original")]).getvalue()
        changed = archive([("app", b"modified")]).getvalue()
        image = archive([(sha(expected) + "/layer.tar", changed)])
        with self.assertRaisesRegex(ValueError, "missing a verified uncompressed layer"):
            layer_bytes(image, ["sha256:" + sha(expected)], len(expected))


if __name__ == "__main__":
    unittest.main()
