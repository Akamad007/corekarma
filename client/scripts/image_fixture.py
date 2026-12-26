"""Small synthetic Docker/OCI archives shared by release and host tests."""
import gzip
from hashlib import sha256
from io import BytesIO
import json
import tarfile

from offline_image import image_config


class ImageFixture:
    def make_export(self, data, *, provider=False, arch="amd64"):
        contents = [data] if isinstance(data, bytes) else data
        self.tag = f"compute-pool-{'provider' if provider else 'client'}:offline-{arch}"
        self.files = {"oci-layout": b'{"imageLayoutVersion":"1.0.0"}'}
        self.config = {"architecture": arch, "os": "linux", "rootfs": {
            "type": "layers", "diff_ids": ["sha256:" + sha256(raw).hexdigest() for raw in contents]},
            "config": {"User": "10001:10001", "WorkingDir": "/state", "Env": ["HOME=/state"],
                       "Entrypoint": ["/usr/local/bin/compute-cli"], "Cmd": ["container-desktop"]}}
        if provider:
            self.config["config"].update({
                "Env": ["PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"],
                "Entrypoint": ["/usr/local/bin/compute-agent"],
                "Cmd": ["run", "/state", "/run/compute-pool/worker.sock"],
            })
        config, config_path = self.blob(json.dumps(self.config).encode(), "config.v1+json")
        layers = [self.blob(gzip.compress(raw, mtime=0), "layer.v1.tar+gzip") for raw in contents]
        self.layer_path = layers[0][1]
        image = {"schemaVersion": 2, "mediaType": "application/vnd.oci.image.manifest.v1+json",
                 "config": config, "layers": [layer for layer, _ in layers]}
        descriptor, _ = self.blob(json.dumps(image).encode(), "manifest.v1+json")
        descriptor["annotations"] = {"io.containerd.image.name": "docker.io/library/" + self.tag,
                                     "org.opencontainers.image.ref.name": "offline-" + arch}
        self.index = {"schemaVersion": 2, "mediaType": "application/vnd.oci.image.index.v1+json",
                      "manifests": [descriptor]}
        self.docker = {"RepoTags": [self.tag], "Config": config_path, "Layers": [path for _, path in layers]}

    def blob(self, data, media):
        digest = sha256(data).hexdigest()
        path = "blobs/sha256/" + digest
        self.files[path] = data
        return {"mediaType": "application/vnd.oci.image." + media, "digest": "sha256:" + digest,
                "size": len(data)}, path

    def write_archive(self):
        self.files["manifest.json"] = json.dumps([self.docker]).encode()
        self.files["index.json"] = json.dumps(self.index).encode()
        with tarfile.open(self.archive, "w:gz") as tar:
            for name, data in self.files.items():
                member = tarfile.TarInfo(name)
                member.size = len(data)
                tar.addfile(member, BytesIO(data))

    def verify(self):
        self.write_archive()
        return image_config(self.archive, self.tag)
