# Kaolinite

Kaolinite provides the document backend for the Ox terminal text editor.

## Editing benchmark

Run the benchmark from the workspace root with release optimizations:

```sh
cargo run -p kaolinite --release --example benchmark
cargo run -p kaolinite --release --example benchmark -- "path/to/large-file.txt"
```

By default the example generates a 300,000-line temporary file with tabs and
wide Unicode characters. A supplied file is opened
for reading and edits stay in memory.

The table reports the median duration in microseconds for each operation.
Fast operations can fall below the system timer's resolution.
It measures file opening, initial viewport
preparation, paging with and without line preparation, character insertion and
deletion, short text paste and deletion, and committing, undoing, and redoing an
edit. Paging uses a 100×40 viewport and covers up to 256 pages per direction.
Files too short to page omit the paging rows, and empty files omit the edit rows.

Fixture generation and terminal rendering are outside the measurements. File
open timings reflect the operating system's file cache. Editing and history
measurements use the first line with only the initial viewport prepared. Use
the same file when comparing revisions.
