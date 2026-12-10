#!/bin/sh
# Makes the Python venvs of tests/sdk.rs in this folder (.venv and old/.venv, not committed), with the pinned SDKs.
# Then: MAGPIE_SDK_PYTHON=crates/server/tests/sdk/.venv/bin/python MAGPIE_SDK_PYTHON_OLD=crates/server/tests/sdk/old/.venv/bin/python \
#   cargo test --release -p magpie-server --test sdk
set -e
cd "$(dirname "$0")"
uv venv --clear --python 3.13 .venv
uv pip install --python .venv/bin/python -r requirements.txt
uv venv --clear --python 3.13 old/.venv
uv pip install --python old/.venv/bin/python -r requirements-old.txt
