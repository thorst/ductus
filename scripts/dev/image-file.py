#!/usr/bin/env python3
"""What a `docker save`d image is, without Docker: its name, architecture and version label.

    python3 scripts/dev/image-file.py ductus-1.0.0-image-linux-x64.tar.gz
    ghcr.io/thorst/ductus:1.0.0 amd64 1.0.0
"""

import json
import sys
import tarfile

with tarfile.open(sys.argv[1]) as tar:
    (image,) = json.load(tar.extractfile("manifest.json"))
    config = json.load(tar.extractfile(image["Config"]))
print(*image["RepoTags"], config["architecture"], config["config"]["Labels"]["org.opencontainers.image.version"])
