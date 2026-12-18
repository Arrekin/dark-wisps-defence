-- ========================
-- Core infrastructure
-- ========================

CREATE TABLE IF NOT EXISTS entities (
    id INTEGER PRIMARY KEY
);

CREATE TABLE IF NOT EXISTS map_info (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    name TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS game_clock (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    elapsed REAL NOT NULL DEFAULT 0.0
);

-- ========================
-- Economy
-- ========================

CREATE TABLE IF NOT EXISTS stats (
    stat_name TEXT PRIMARY KEY,
    stat_value REAL NOT NULL
);

-- An ordered list of resource amounts. Owners keep the list id in their own row; the list itself
-- does not know its owner.
CREATE TABLE IF NOT EXISTS resource_lists (
    id INTEGER PRIMARY KEY
);

-- One row per entry: its resource kind and amount. Kinds that carry data keep it in the entry
-- tables below, keyed by the entry id; Dark Ore has none.
CREATE TABLE IF NOT EXISTS resource_list_entries (
    id INTEGER PRIMARY KEY,
    list_id INTEGER NOT NULL,
    position INTEGER NOT NULL,
    kind TEXT NOT NULL,
    amount INTEGER NOT NULL,
    UNIQUE (list_id, position),
    FOREIGN KEY(list_id) REFERENCES resource_lists(id)
);

CREATE TABLE IF NOT EXISTS resource_list_entry_essences (
    entry_id INTEGER PRIMARY KEY,
    essence_type TEXT NOT NULL,
    FOREIGN KEY(entry_id) REFERENCES resource_list_entries(id)
);

CREATE TABLE IF NOT EXISTS resource_list_entry_shards (
    entry_id INTEGER PRIMARY KEY,
    shard_type TEXT NOT NULL,
    shard_tier TEXT NOT NULL,
    FOREIGN KEY(entry_id) REFERENCES resource_list_entries(id)
);

-- Single row: the list holding the player's stock.
CREATE TABLE IF NOT EXISTS stock (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    list_id INTEGER NOT NULL,
    FOREIGN KEY(list_id) REFERENCES resource_lists(id)
);

-- ========================
-- Map layout
-- ========================

-- A grid location is a cell at an altitude level, stored as its `AltitudeLevel` name.
CREATE TABLE IF NOT EXISTS grid_coords (
    entity_id INTEGER,
    x INTEGER,
    y INTEGER,
    level TEXT NOT NULL,
    FOREIGN KEY(entity_id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS grid_imprints (
    id INTEGER PRIMARY KEY,
    shape TEXT NOT NULL,
    width INTEGER,
    height INTEGER,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS world_positions (
    entity_id INTEGER PRIMARY KEY,
    x REAL NOT NULL,
    y REAL NOT NULL,
    FOREIGN KEY(entity_id) REFERENCES entities(id)
);

-- Lifetime of a time-bound entity, in absolute game-clock seconds.
CREATE TABLE IF NOT EXISTS time_bounds (
    entity_id INTEGER PRIMARY KEY,
    starts_at REAL NOT NULL,
    ends_at REAL NOT NULL,
    FOREIGN KEY(entity_id) REFERENCES entities(id)
);

-- ========================
-- Buildings (shared)
-- ========================

CREATE TABLE IF NOT EXISTS integrity_points (
    entity_id INTEGER PRIMARY KEY,
    current REAL NOT NULL,
    FOREIGN KEY(entity_id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS disabled_by_player (
    entity_id INTEGER PRIMARY KEY,
    FOREIGN KEY(entity_id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS walls (
    id INTEGER PRIMARY KEY,
    style TEXT NOT NULL,
    FOREIGN KEY(id) REFERENCES entities(id)
);

-- One row per ramp, recording its uphill side.
CREATE TABLE IF NOT EXISTS wall_ramps (
    id INTEGER PRIMARY KEY,
    high_side TEXT NOT NULL,
    FOREIGN KEY(id) REFERENCES walls(id)
);

-- One row per hollowed side of a flat wall. Solid walls and ramps have no rows.
CREATE TABLE IF NOT EXISTS wall_hollowed_sides (
    id INTEGER NOT NULL,
    side TEXT NOT NULL,
    PRIMARY KEY (id, side),
    FOREIGN KEY(id) REFERENCES walls(id)
);

CREATE TABLE IF NOT EXISTS main_bases (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS energy_relays (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS mining_complexes (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS dark_ores (
    id INTEGER PRIMARY KEY,
    amount INTEGER NOT NULL,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS exploration_centers (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS forges (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS quantum_fields (
    id INTEGER PRIMARY KEY,
    current_layer INTEGER NOT NULL,
    current_layer_progress REAL NOT NULL,
    FOREIGN KEY(id) REFERENCES entities(id)
);

-- ========================
-- Towers
-- ========================

CREATE TABLE IF NOT EXISTS tower_cannons (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS tower_blaze_mortars (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS tower_blasters (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS tower_flamethrowers (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS tower_lasers (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS tower_sunlances (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS tower_rocket_launchers (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS tower_emitters (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS tower_infernos (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS tower_starwells (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS tower_fields (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS tower_crucibles (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS tower_lamps (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS tower_napalm_batteries (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS tower_skyflares (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

-- How far each shooting tower is into its reload, in seconds.
CREATE TABLE IF NOT EXISTS tower_shooting_timers (
    entity_id INTEGER PRIMARY KEY,
    elapsed REAL NOT NULL,
    FOREIGN KEY(entity_id) REFERENCES entities(id)
);

-- Turret angle of towers with a rotating top, in radians.
CREATE TABLE IF NOT EXISTS tower_top_rotations (
    entity_id INTEGER PRIMARY KEY,
    angle REAL NOT NULL,
    FOREIGN KEY(entity_id) REFERENCES entities(id)
);

-- ========================
-- Shards
-- ========================

-- One row per socket, identified by holder_id and content_id. A NULL shard_tier accepts any tier.
-- socketed_shard_type and socketed_shard_tier are NULL when empty. State is Active, Disabled, or Removed.
-- awaited_order_id links to a pending root order; NULL means no order.
CREATE TABLE IF NOT EXISTS shard_sockets (
    id INTEGER PRIMARY KEY,
    holder_id INTEGER NOT NULL,
    content_id TEXT NOT NULL,
    shard_type TEXT NOT NULL,
    shard_tier TEXT,
    description TEXT NOT NULL,
    state TEXT NOT NULL,
    socketed_shard_type TEXT,
    socketed_shard_tier TEXT,
    awaited_order_id INTEGER,
    UNIQUE (holder_id, content_id)
);

-- Per-tier modifier contributions of a socket.
CREATE TABLE IF NOT EXISTS shard_socket_contributions (
    socket_row_id INTEGER NOT NULL,
    shard_tier TEXT NOT NULL,
    modifier_type TEXT NOT NULL,
    value REAL NOT NULL,
    PRIMARY KEY (socket_row_id, shard_tier, modifier_type),
    FOREIGN KEY(socket_row_id) REFERENCES shard_sockets(id)
);

-- Shard types the player has unlocked for forging (membership only).
CREATE TABLE IF NOT EXISTS shard_blueprints (
    shard_type TEXT PRIMARY KEY
);

-- Single row: the entity holding the global forging queue.
CREATE TABLE IF NOT EXISTS global_forging_queue (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    entity_id INTEGER NOT NULL,
    FOREIGN KEY(entity_id) REFERENCES entities(id)
);

-- Root orders store queue_holder_id and queue_position; ingredient orders store parent_id.
-- forge_id and remaining_secs are NULL unless the order is in progress.
CREATE TABLE IF NOT EXISTS shard_orders (
    id INTEGER PRIMARY KEY,
    shard_type TEXT NOT NULL,
    shard_tier TEXT NOT NULL,
    queue_holder_id INTEGER,
    queue_position INTEGER,
    parent_id INTEGER,
    forge_id INTEGER,
    remaining_secs REAL,
    FOREIGN KEY(id) REFERENCES entities(id)
);

-- Whether each Forge accepts orders from the global queue.
CREATE TABLE IF NOT EXISTS forge_queue (
    forge_id INTEGER PRIMARY KEY,
    works_global INTEGER NOT NULL,
    FOREIGN KEY(forge_id) REFERENCES entities(id)
);

-- ========================
-- Projectiles
-- ========================

-- `progress` runs from 0.0 at the origin to 1.0 at the target.
CREATE TABLE IF NOT EXISTS lobs (
    entity_id INTEGER PRIMARY KEY,
    origin_x REAL NOT NULL,
    origin_y REAL NOT NULL,
    target_x REAL NOT NULL,
    target_y REAL NOT NULL,
    duration REAL NOT NULL,
    apex REAL NOT NULL,
    progress REAL NOT NULL DEFAULT 0,
    FOREIGN KEY(entity_id) REFERENCES entities(id)
);

-- `launch_at` is the launch time in absolute game-clock seconds.
CREATE TABLE IF NOT EXISTS projectile_launch_counters (
    entity_id INTEGER PRIMARY KEY,
    launch_at REAL NOT NULL,
    FOREIGN KEY(entity_id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS cannonballs (
    id INTEGER PRIMARY KEY,
    damage REAL NOT NULL,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS fireballs (
    id INTEGER PRIMARY KEY,
    damage REAL NOT NULL,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS napalm_bombs (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

-- `launched_at` is in absolute game-clock seconds, `dealt_until` in seconds after it.
CREATE TABLE IF NOT EXISTS skyflares (
    id INTEGER PRIMARY KEY,
    origin_x REAL NOT NULL,
    origin_y REAL NOT NULL,
    target_x INTEGER NOT NULL,
    target_y INTEGER NOT NULL,
    launched_at REAL NOT NULL,
    dealt_until REAL NOT NULL,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS blaster_darts (
    id INTEGER PRIMARY KEY,
    vector_x REAL NOT NULL,
    vector_y REAL NOT NULL,
    damage REAL NOT NULL,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS rockets (
    id INTEGER PRIMARY KEY,
    target_wisp_id INTEGER,
    heading REAL NOT NULL,
    damage REAL NOT NULL,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS ripples (
    id INTEGER PRIMARY KEY,
    max_radius REAL NOT NULL,
    current_radius REAL NOT NULL,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS napalms (
    id INTEGER PRIMARY KEY,
    FOREIGN KEY(id) REFERENCES entities(id)
);

-- ========================
-- Wisps
-- ========================

CREATE TABLE IF NOT EXISTS wisps (
    id INTEGER PRIMARY KEY,
    wisp_type TEXT NOT NULL,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS brittle_effects (
    id INTEGER PRIMARY KEY,
    target_id INTEGER NOT NULL,
    source_id INTEGER,
    damage_multiplier REAL NOT NULL DEFAULT 1.0,
    FOREIGN KEY(id) REFERENCES entities(id)
);

CREATE TABLE IF NOT EXISTS expedition_drones (
    id INTEGER PRIMARY KEY,
    home_base_id INTEGER NOT NULL,
    state TEXT NOT NULL,
    mission_target_id INTEGER,
    heading REAL NOT NULL,
    waypoint_x REAL NOT NULL,
    waypoint_y REAL NOT NULL,
    fuel_current REAL NOT NULL,
    fuel_max REAL NOT NULL,
    FOREIGN KEY(id) REFERENCES entities(id)
);

-- ========================
-- Objectives
-- ========================

-- Objective roots. `activated_by` is the moment entity that activates this
-- objective (nullable: terminal objectives don't need one).
CREATE TABLE IF NOT EXISTS objectives (
    id INTEGER PRIMARY KEY,
    id_name TEXT NOT NULL,
    state TEXT NOT NULL,
    activated_by INTEGER,
    FOREIGN KEY(id) REFERENCES entities(id)
);

-- Kill-wisps goals. `current` is the kill count since activation (always present).
CREATE TABLE IF NOT EXISTS goal_kill_wisps (
    id INTEGER PRIMARY KEY,
    objective_id INTEGER NOT NULL,
    state TEXT NOT NULL,
    target INTEGER NOT NULL,
    current INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY(id) REFERENCES entities(id)
);

-- Clear-quantum-fields goals. Counter is derived at runtime from the live world
-- (count of QuantumField entities with QuantumFieldSolved) — not persisted.
CREATE TABLE IF NOT EXISTS goal_clear_quantum_fields (
    id INTEGER PRIMARY KEY,
    objective_id INTEGER NOT NULL,
    state TEXT NOT NULL,
    FOREIGN KEY(id) REFERENCES entities(id)
);

-- Time allowance restrictions (maintenance polarity: satisfied at activation,
-- failed on expiry). `elapsed` is always present (0.0 until activated).
CREATE TABLE IF NOT EXISTS restriction_time_allowance (
    id INTEGER PRIMARY KEY,
    objective_id INTEGER NOT NULL,
    state TEXT NOT NULL,
    seconds REAL NOT NULL,
    elapsed REAL NOT NULL DEFAULT 0.0,
    FOREIGN KEY(id) REFERENCES entities(id)
);

-- Generic moments table. Each row is a moment entity owned by a parent
-- (self-parented for standalone moments like game start). `kind` is the
-- MomentKind::KIND string (persistence tag + loader registration).
-- `fired_count` is universal firing state (0 = not fired, >=1 = fired;
-- repeatable moments keep incrementing).
CREATE TABLE IF NOT EXISTS moments (
    id INTEGER PRIMARY KEY,
    parent_id INTEGER NOT NULL,
    kind TEXT NOT NULL,
    fired_count INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY(id) REFERENCES entities(id)
);

-- ========================
-- Summonings
-- ========================

-- Wisp spawners. Main table holds scalars + enum discriminators.
-- Variant-specific data lives in per-variant child tables.
CREATE TABLE IF NOT EXISTS summonings (
    id INTEGER PRIMARY KEY,
    id_name TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'Inactive',
    activated_by INTEGER,
    tempo_kind TEXT NOT NULL,
    limit_count INTEGER,
    area_kind TEXT NOT NULL,
    produced INTEGER NOT NULL DEFAULT 0,
    next_spawn_time REAL NOT NULL DEFAULT 0,
    FOREIGN KEY(id) REFERENCES entities(id)
);

-- SpawnTempo::Continuous
CREATE TABLE IF NOT EXISTS summoning_tempo_continuous (
    summoning_id INTEGER PRIMARY KEY,
    seconds REAL NOT NULL,
    jitter REAL NOT NULL DEFAULT 0,
    bulk_count INTEGER NOT NULL DEFAULT 1,
    FOREIGN KEY(summoning_id) REFERENCES entities(id)
);

-- SpawnArea::Coords
CREATE TABLE IF NOT EXISTS summoning_area_coords (
    summoning_id INTEGER NOT NULL,
    x INTEGER NOT NULL,
    y INTEGER NOT NULL,
    FOREIGN KEY(summoning_id) REFERENCES entities(id)
);

-- SpawnArea::Rect
CREATE TABLE IF NOT EXISTS summoning_area_rect (
    summoning_id INTEGER PRIMARY KEY,
    origin_x INTEGER NOT NULL,
    origin_y INTEGER NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    level TEXT NOT NULL,
    FOREIGN KEY(summoning_id) REFERENCES entities(id)
);

-- SpawnArea::Edge
CREATE TABLE IF NOT EXISTS summoning_area_edge (
    summoning_id INTEGER PRIMARY KEY,
    side TEXT NOT NULL,
    FOREIGN KEY(summoning_id) REFERENCES entities(id)
);

-- Wisp mix per summoning
CREATE TABLE IF NOT EXISTS summoning_wisp_types (
    summoning_id INTEGER NOT NULL,
    wisp_type TEXT NOT NULL,
    FOREIGN KEY(summoning_id) REFERENCES entities(id)
);

-- ========================
-- Research
-- ========================

-- One row per research instance present on the map. `content_id` is the authored
-- identity. `progress` and `state` are nullable: present for an enabled research
-- (one with `ResearchRuntime`), NULL for a disabled one. The pair encodes
-- enablement together — a row cannot express a half-state. `cost_list_id` is the
-- resource list holding the research's cost.
CREATE TABLE IF NOT EXISTS researches (
    id INTEGER PRIMARY KEY,
    content_id TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    icon_path TEXT NOT NULL,
    duration_secs REAL NOT NULL,
    progress REAL,
    state TEXT,
    cost_list_id INTEGER NOT NULL,
    FOREIGN KEY(id) REFERENCES entities(id),
    FOREIGN KEY(cost_list_id) REFERENCES resource_lists(id)
);

-- One row per UnlockShardBlueprint outcome instance present on the map.
-- `parent_id` is the outcome's parent entity (e.g. the research that carries
-- it), carried through save/load for `OutcomeOf` remap. Display data is not
-- persisted — it is derived from `ShardType` via the Almanach on load.
CREATE TABLE IF NOT EXISTS unlock_shard_blueprint_outcomes (
    id INTEGER PRIMARY KEY,
    parent_id INTEGER NOT NULL,
    shard_type TEXT NOT NULL,
    FOREIGN KEY(id) REFERENCES entities(id)
);

-- One row per underground cell excavated into an open pit.
CREATE TABLE IF NOT EXISTS excavation_pits (
    x INTEGER NOT NULL,
    y INTEGER NOT NULL,
    PRIMARY KEY (x, y)
);

-- One row per underground cell excavated into a ramp or a tunnel.
CREATE TABLE IF NOT EXISTS excavation_shapes (
    x INTEGER NOT NULL,
    y INTEGER NOT NULL,
    PRIMARY KEY (x, y)
);

-- One row per excavated ramp, recording its uphill side.
CREATE TABLE IF NOT EXISTS excavation_ramps (
    x INTEGER NOT NULL,
    y INTEGER NOT NULL,
    high_side TEXT NOT NULL,
    PRIMARY KEY (x, y),
    FOREIGN KEY(x, y) REFERENCES excavation_shapes(x, y)
);

-- One row per hollowed side of a flat excavation. Solid refills and ramps have no rows.
CREATE TABLE IF NOT EXISTS excavation_hollowed_sides (
    x INTEGER NOT NULL,
    y INTEGER NOT NULL,
    side TEXT NOT NULL,
    PRIMARY KEY (x, y, side),
    FOREIGN KEY(x, y) REFERENCES excavation_shapes(x, y)
);
