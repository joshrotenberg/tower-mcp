#!/bin/sh
# Fetches the embedding model basic-memory needs for indexing and search (BAAI/bge-small-en-v1.5,
# about 65 MB, from the Hugging Face hub) into the git-ignored work directory. The replay entries
# point both the original and the port at this copy and run offline. Run once before check-port.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
UP=$HERE/../../upstream
OUT=$UP/_work/py-basic-memory-fastembed
mkdir -p "$OUT"
cd "$OUT"
"$UP/pypi/basic-memory/.venv/bin/python" -I -c "
import sys
from fastembed import TextEmbedding
model = TextEmbedding('BAAI/bge-small-en-v1.5', cache_dir=sys.argv[1])
print('model ready, dimensions:', len(list(model.embed(['hello']))[0]))" "$OUT"
