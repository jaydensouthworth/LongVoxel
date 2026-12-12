# Ground navigation

Use `WorldVoxels::ground_path` to plan a local walk. Supply the current `Character`, the desired foot position in world metres, and `GroundLimits`. The start and goal must have a solid surface under the character and room for its full collision box. A headless game can obtain the collision resource from `scene.character_world()`. A simulation can use its existing `WorldVoxels` resource.

The search moves along four horizontal directions. It can connect directly to the exact goal inside the final stride. On level ground the planner checks that the entire swept box is clear and the full centre line has continuous solid support. Otherwise it checks the grounded character controller at intervals of at most one voxel along either axis. This tests the approach, rise, ceiling clearance, landing and downward step against the same solid cells used for walking. The search distinguishes a passage under a bridge from a route over it. Liquids and noncolliding foliage do not provide support.

```rust
let mut search = world.ground_path(character, target_feet, GroundLimits::default())?;
// Each gameplay tick, until the search reports a terminal state.
let status = search.advance(&mut world, 4)?;
if status == GroundStatus::Found {
    let route = search.route().unwrap();
    // Keep the waypoint index with this character across ticks.
    let progress = route.walk(&mut waypoint, &mut world, &mut character,
                              walk_speed, gravity, dt)?;
}
```

The default search stays within 16 m of the start on each axis, uses a 0.5 m horizontal stride and allows 2,048 node expansions in total. A smaller stride can find tighter turns. `advance` limits the number of frontier entries examined in this call. Zero pauses the search. Choose the per-tick budget from measurements with your scene’s collision source. The first request for a collision chunk can include procedural generation.

| Status | Meaning |
| --- | --- |
| `Searching` | More work is available on the next tick |
| `Found` | The returned waypoints include both supported endpoints |
| `BlockedStart`, `BlockedGoal` | The specified stance overlaps solids or lacks support |
| `OutsideBounds` | The goal lies outside the local search box |
| `Unreachable` | The frontier was exhausted at the chosen stride and bounds |
| `BudgetExhausted` | The total node limit was reached with work pending |
| `Invalidated` | The collision data changed or the caller supplied another world |

Forward inclusive scene edit boxes to `world.forget(lo, hi)`, as the viewer does for walking. A retained route exposes `is_current`. Advancing a search or walking its route also checks the collision data. A blocked follower can replan from its current stance.

An active search watches tiles covering its search radius. On success the
watch shrinks to the route's bounding box plus body clearance, support
and possible steps along the connectors. Tiles start at one metre and
grow with the box. A change anywhere in one of those tiles can invalidate
the result, including a change just off the path. Distant edits leave the
result usable. Watches hold no terrain data. Ordinary chunk eviction
preserves them. A world replacement or explicit `world.clear()` invalidates
all watches.

The authored course has seven stone treads and a two-metre obstruction across the direct approach. Run the headless command from the project root to plan and physically walk to the fourth tread.

```sh
cargo run -p voxel-app -- --scene crates/voxel-scene/tests/data/navigation/navigation.scene.ron --nav-to 4.75,0.25,0.1375
cargo test -p voxel-scene --test navigation
cargo test --release -p voxel-scene --test navigation measure_bounded_authored_route -- --ignored --nocapture
cargo test --release -p voxel-scene --test navigation measure_route_validation_for_a_crowd -- --ignored --nocapture
cargo test -p voxel-sim --lib navigation::
```

`--pos x,y,z` overrides the spawn eye and `--walk-step-m` overrides the walker’s maximum step. The `--nav-to` location is a foot position.

Three paired release runs on one Ryzen 7 9800X3D core expanded the same
29 nodes on the course. The level-ground test reduced warm p99 from
0.477–0.480 to 0.231–0.236 ms. Four-entry slices fell from 0.091–0.092
to 0.050 ms p99. A distant edit followed by checks of 1,024 routes took
7.84–9.59 microseconds p99 with the new search. Tests compare 12,288
edges to the original controller, retain a pending search across 10,000
distant edits and check local invalidation at both signed 2,000 km sites.
