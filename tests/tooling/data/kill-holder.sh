#!/usr/bin/env bash
# ⟨TLS-332⟩ kill-holder.sh <target dir>: kill the process that holds that folder's heal
# locks (`target_heal.py hold`) and return only once it is gone. A killed process lives on
# until it gets the CPU (34 ms seen on a busy core): ci-steps then still saw its holder, and
# a test of a dead one failed a gate. Not `pgrep` again: it misses a process that is dying.
for p in $(pgrep -f "hold --target-dir $1( |\$)"); do
    kill -KILL "$p"
    while s=$(ps -o stat= -p "$p") && [[ "$s" != Z* ]]; do sleep 0.01; done
done
