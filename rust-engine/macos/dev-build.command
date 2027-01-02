#!/bin/bash
# Double-click in Finder: pull the latest code, build BierWave.app, and open it. Output also goes to rust-engine/build.log.
cd "$(dirname "$0")/../.." || exit 1
echo "== Pulling latest code"; git pull --ff-only 2>&1 | tail -2
cd rust-engine || exit 1
echo "== Building (first build takes a few minutes)"
if bash macos/build.sh > build.log 2>&1; then
    tail -1 build.log
    if [ -w /Applications ]; then
        rm -rf /Applications/BierWave.app.new
        ditto --norsrc --noextattr build/app.noindex/BierWave.app /Applications/BierWave.app.new
        rm -rf /Applications/BierWave.app && mv /Applications/BierWave.app.new /Applications/BierWave.app
        echo "== Installed in Applications"; open /Applications/BierWave.app
    else
        echo "== Opening the app"; open build/app.noindex/BierWave.app
    fi
else
    grep -E "error:" build.log | head -15
    echo "== Build failed; full output in rust-engine/build.log"
fi
