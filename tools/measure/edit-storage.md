# Edited blocks and brush history

These are CPU measurements on a Ryzen 7 9800X3D with release builds on
Linux, 2026-12-11. The timed paths end in the engine. They exclude drawing,
world streaming and the editor. A 4 ms frame also has to pay for those.

## Decoded blocks

A written bit distinguishes an override to air from a missing override.
The 4,096 written bits always occupy 512 bytes. The figures below cover
that mask and the material arrays. The chunk header, indices, allocation
metadata and shared ownership are additional.

| Contents of a newly decoded 16³ block | Material storage | Bytes with mask |
| --- | --- | ---: |
| One ID | Inline | 512 |
| One different voxel | Inline index and IDs | 512 |
| Two IDs | One bit per voxel | 1,024 |
| Three through sixteen IDs | Four bits per voxel, 16 IDs and a count | 2,577 |
| More than sixteen IDs | One byte per voxel | 4,608 |

Writes can promote a block. Overwriting an entire block can reset it to
one ID. Partial writes can leave unused palette entries until the next
decode. V1 records still store the same written masks and IDs in order.
The file-backed reader charges the heap storage of the representation it
actually retains, including the chunk and shared pointer overhead.

Two runs per build in old, new, new, old order visited 64 different
pages in the 19,496,604-byte file fixture with warm filesystem caches.
Each page contained 128 mixed blocks. Under the same 2 MiB clean budget,
the previous reader kept three pages (1,784,952 bytes) and the new reader
kept fifteen (2,058,840 bytes). Both read 9,749,703 bytes of compressed
payload. The median first visit went from 1.587–1.588 to 1.327–1.335 ms.
Opening and visiting all sites went from 108.59–108.77 to 91.52–91.56 ms.

## Writable blocks

The same test source ran against the previous dense implementation and
the new implementation in old, new, new, old order. Each distribution
used a separate process. The test writes 16,384 blocks, visits 4,194,304
cells including repeated reads and checks the material sum. Sparse has
two writes per block. Each of the other rows has 256 writes per block.

| Distribution | Old process RSS, KiB | New process RSS, KiB | Old writes, ms | New writes, ms |
| --- | ---: | ---: | ---: | ---: |
| Sparse, air and one other ID | 80,600–80,608 | 14,864–14,888 | 22.1–24.5 | 4.58–4.76 |
| Alternating air and a material | 80,596–80,668 | 23,272–23,352 | 99.4–109.3 | 40.9–42.2 |
| 13 IDs | 80,616–80,668 | 48,108–48,180 | 101.1–104.7 | 50.0–50.6 |
| 251 IDs | 80,604–80,632 | 83,000–83,060 | 103.1–105.1 | 57.6–57.8 |

The 251-ID case still needs a dense array and the process used about
2.4 MiB more memory. Thirteen-ID reads took 36.0–36.3 ms, up from
34.3–35.6 ms. Two-ID reads took 33.5–33.7 ms, down from 33.7–34.5 ms.

## Painting

The brush moves by one voxel per sample through seven positions across
the origin. The cube is 80 voxels (5 m) on a side. The ball has a radius
of 38 voxels and a fractional centre. One cycle captures the old cells,
paints, undoes and redoes. The first sample is included. Each run sorts
128 samples and uses zero-based index 126 for p99.

| CPU operation | Old median, ms | New median, ms | Old p99, ms | New p99, ms |
| --- | ---: | ---: | ---: | ---: |
| Cube fill | 10.71–10.79 | 0.0476–0.0478 | 15.51–15.76 | 0.0556–0.0574 |
| Cube cycle | 35.10–35.55 | 0.815–0.817 | 38.50–38.57 | 0.950–1.015 |
| Ball cycle, air and solid | 16.65–17.32 | 1.579–1.584 | 18.37–18.47 | 1.804–1.807 |
| Ball cycle, 23 IDs | 16.69–17.21 | 2.469–2.471 | 21.25–23.86 | 2.675–3.174 |

The single-voxel history case took 1.02 µs at the median, up from
0.88–0.90 µs. Writing just one voxel took 50 ns at the median in both.

## Reproduce

Run inside `nix develop`. Use an empty scratch directory for the file
fixture, then rerun the last command against that directory to time reads.

```sh
for pattern in uniform sparse pair palette full
do
    LV_EDIT_PATTERN=$pattern cargo test --release --offline --locked -p voxel-engine --test edit_storage writable_blocks -- --ignored --nocapture
done
cargo test --release --offline --locked -p voxel-engine --test edit_storage brush_cycles -- --ignored --nocapture
export LV_EDIT_MEASURE_DIR=$(mktemp -d)
cargo test --release --offline --locked -p voxel-scene --lib measured_file_pages -- --ignored --nocapture
```
