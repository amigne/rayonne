# Reading CBR comics (RAR archives)

_Status: implemented with the `rar-reader` crate (#53)._

## Decision

CBR files are read on the server with
[`rar-reader`](https://crates.io/crates/rar-reader), a port to Rust of
libarchive's RAR readers.

| Option | Licence | Why |
|---|---|---|
| **`rar-reader`** | BSD-2-Clause | **Chosen.** Compatible with AGPL-3.0, no `unsafe` code, no C or C++ and no other dependency, so it builds the same on amd64 and arm64 |
| `unrar` | unRAR licence | Not a free licence: AGPL-3.0 would need an exception. Also C++ code reading untrusted files |
| `compress-tools` (libarchive) | BSD-2-Clause for libarchive | Needs a system library on every machine and image, and is C code reading untrusted files |
| `rars`, `rarchive`, `unrar-rs` | Various | Much larger or with `unsafe` code |

The notices in the crate's `LICENSE` and `NOTICE` must accompany binary
distributions, as for the other dependencies.

## What cannot be read

These archives cannot be read online, and a message says why. Only those split into several parts
are refused when they are added:

- password-protected archives;
- archives split into several parts;
- "solid" RAR 4 archives, where each file depends on the previous ones (solid
  RAR 5 archives work);
- the compression of RAR 2 and older, and of RAR 7.

## Handling untrusted archives

- Pages are decompressed one at a time, and the paths inside an archive are never used to
  write a file, so they cannot be used to escape a folder. A comic or a page of more than
  64 MiB is, as a whole, unencrypted and without a name, in the temporary folder.
- Each page, the RAR decoder's memory and the number of entries are limited.
- The type of an archive comes from its content, not from its extension.
- Open comics are cached in memory within a budget, and dropped when idle.
