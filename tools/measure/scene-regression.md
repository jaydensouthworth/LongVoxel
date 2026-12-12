# Scene reference audit, 2026-12-11

The previous reference records the early scene extraction. A capture of
`6a6c072` and a fresh run of `2a7d98f` exposed two independent changes.
The controls below isolated them before updating the reference.

## World bytes

Change `f2cd1d8` moved a shared material from the material array into
eligible leaf records. This changes the node and material byte streams
even when the decoded world is identical. In an isolated build of
`2a7d98f`, disabling that packing choice and rebuilding from scratch
reproduced all nine previous triplets of node, material and normal hashes.
The nine cases are the near and far trees for the four Alpine configurations
and the yard's near tree. The production builds retain the packed leaves.
Normal hashes matched throughout.

## Interaction precision

Changes `36f6efd` and `7fa705c` keep world positions in double precision
and use the first crossed voxel for interaction. The simulated dig and
drop tests derive their starting points from the camera. In a second
isolated build, restoring the previous sampled aim and single-precision
origin reproduced the old counts with the new packed tree.

| Check | Previous and restored aim | Current aim |
| --- | ---: | ---: |
| Ground voxels cut round | 41,370 | 41,538 |
| Post and heap pieces | 91 | 93 |
| Pieces written back | 507 | 509 |
| Spring after 120 seconds | 48,108 m³ | 48,117 m³ |
| Spring tiles | 89 | 89 |
| Post voxels left standing | 0 | 0 |
| Loose bodies remaining | 0 | 0 |

In the yard, rounding the pile origin moved X by about 13 micrometres,
from 511.0621777176857 to 511.0621643066406 m. The two piles came to
rest in different arrangements. Restoring the old origin reduced the
mean image difference against the old run from 4.5906 to 0.2402 on a
0–255 scale and the fraction of pixels exceeding 8 from 9.3940% to
0.0935%. All 21 bodies went to sleep in both runs. The precise origin
is important for distant tool use. The signed-world tests independently
check neighbouring voxel selection at two million metres.

## Repeat with compact edit storage

Two full captures used the same eight Rayon threads, release profile,
project and headless GPU. Each executable was copied privately and
matched all 29 expected shader modules. All 44 lines outside the unit
and integration test summaries matched between `2a7d98f` and `1ec344d`.
Both near and far streamed trees matched fresh builds with edits after
the 300 m and 6 km moves. The nine-voxel wall survived. The latter
build ran 498 tests with 51 opt-in tests skipped. The counts in section
7 change as tests are added.

| View | Mean maximum channel difference, out of 255 | Pixels beyond 8 |
| --- | ---: | ---: |
| Alpine, effects off | 0.0367 | 0.0264% |
| Alpine, all effects | 0.0269 | 0.0025% |
| Flight | 0.0456 | 0.0402% |
| Yard | 0.2322 | 0.0091% |
| Yard with bodies | 0.1895 | 0.0071% |

Alpine's comparison thresholds are 0.1 in the mean and 0.1% of pixels
above 8. The yard has larger variations on grazing grass. Applying the
Alpine mean threshold there would fail both yard images. The previous
comparison gave 0.2343 on the empty yard. Keep the yard measurements
visible alongside the exact geometry and settling checks.

## Repeat after traversal and character changes

Build `02fa8b5` passed 528 tests, with 53 opt-in tests skipped. All nine
sections completed. Compared with `1ec344d`, all output lines outside
the test counts still matched. This includes the nine tree hashes, both
streaming moves, the post, the pile and the spring. The executable
matched its 34 shader modules. The two yard means remain consistent
with the previous run.

| View | Mean maximum channel difference, out of 255 | Pixels beyond 8 |
| --- | ---: | ---: |
| Alpine, effects off | 0.0378 | 0.0307% |
| Alpine, all effects | 0.0239 | 0.0020% |
| Flight | 0.0469 | 0.0393% |
| Yard | 0.2310 | 0.0093% |
| Yard with bodies | 0.1874 | 0.0082% |

## Repeat after templates, viewport, pipeline and packaging changes

Build `664e154` completed all nine sections with 558 passing tests and
58 opt-in tests skipped. The reference was `02fa8b5`. Removing only the
test counts left identical text, including the tree hashes and both
streaming comparisons. The binary matched all 34 shader modules.

| View | Mean maximum channel difference, out of 255 | Pixels beyond 8 |
| --- | ---: | ---: |
| Alpine, effects off | 0.0372 | 0.0302% |
| Alpine, all effects | 0.0233 | 0.0019% |
| Flight | 0.0464 | 0.0412% |
| Yard | 0.2324 | 0.0073% |
| Yard with bodies | 0.1899 | 0.0087% |

## Repeat after repeated placements and live reimport

Build `df66c12` completed all nine sections. There were 568 passing tests
and 59 opt-in tests skipped. The reference was `664e154`. Excluding the
test counts, the text matched exactly. In particular, the regenerated
near and far trees kept their hashes, and both streaming moves matched
a fresh build. The release matched all 34 shader modules.

| View | Mean maximum channel difference, out of 255 | Pixels beyond 8 |
| --- | ---: | ---: |
| Alpine, effects off | 0.0369 | 0.0281% |
| Alpine, all effects | 0.0236 | 0.0021% |
| Flight | 0.0470 | 0.0439% |
| Yard | 0.2327 | 0.0093% |
| Yard with bodies | 0.1907 | 0.0078% |

## Repeat after mesh reflections, reversed depth and sun visibility fixes

Build `27bf053` completed all nine sections with 580 passing tests and
65 opt-in tests skipped. The comparison with `df66c12` matched every
line except the test counts, including the tree hashes and streaming
checks. Both the lighting cache fingerprint and single-tree sun
visibility changed intentionally. Use this run as the new lighting
reference. The differences below exceed the previous repeat noise.

| View | Mean maximum channel difference, out of 255 | Pixels beyond 8 |
| --- | ---: | ---: |
| Alpine, effects off | 0.0443 | 0.0569% |
| Alpine, all effects | 0.0289 | 0.0241% |
| Flight | 0.1243 | 0.2441% |
| Yard | 0.6272 | 0.7193% |
| Yard with bodies | 0.5631 | 0.7041% |

In a separate control on `fcaeb2a`, changing only the sun range changed
0.6807% of the yard-with-bodies pixels beyond 8. The stone sphere on
the right now casts a shadow on the grass and shades its underside.
With that fix held constant, changing the cache key changed 0.1468%
beyond 8. The two sets overlap. See the parallel rows test in
`local_lights` for a deterministic check of both fixes.
