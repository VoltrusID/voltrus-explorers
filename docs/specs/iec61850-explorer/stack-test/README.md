# Stack test harness

`main.rs` with this `Cargo.toml` is the client used in `../stack-test-2026-12-07.md`. It is not part of the
workspace. To rerun:

```sh
git clone https://github.com/mz-automation/libiec61850 && cd libiec61850 && git checkout 6e265c5
mkdir build && cd build && cmake .. -DBUILD_EXAMPLES=ON && make server_example_basic_io server_example_control
(cd examples/server_example_basic_io && ./server_example_basic_io 10112 &)
(cd examples/server_example_control && ./server_example_control 10113 &)
# in a copy of this folder (cargo init, then these two files):
find /path/to/libiec61850 \( -iname '*.cid' -o -iname '*.icd' -o -iname '*.scd' -o -iname '*.iid' \) -print0 \
  | sort -z | xargs -0 cargo run -- 10112 10113
```
