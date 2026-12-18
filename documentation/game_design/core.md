# Essences 
They represent a characteristic that has certain pull on object identity. Like a quantified representation of a concept.

| Essence  | Affliction      |
| -------- | --------------- |
| Fire     | Burn            |
| Water    | Wet             |
| Light    | Radiant         |
| Electric | Charged         |
| Holy     | Sanctified      |
| Smoke    | Obscured        |
| Steam    | Pressurized     |
| Storm    | Gathering Storm |
| Life     | Growth          |
Essences are the building material of wisps, hence one way of collecting them is to eliminate wisps.

General design principles for essences:
- Effect essences should at least on paper remain a toolbox of the player. No overdrive should strictly punish player without a hatch or scenario where it can be leverage by the player (example: triggering transformation may be the only way to farm certain essence on map that naturally do not spawn wisps of given essence.)
- Wild combos and interactions are welcome. We aim for the fun over balance. Whatever turns out to be too broken, we will adjust after testing. 

### Afflictions
They happen when the level of alien essence invades the target and begins disrupting target object. The disruption type is usually generic, but there may be defined dedicated override for certain pairs. They also act as conductors and enablers for other effects. 

If there are more than one invading essence, they compete for who crosses the overdrive threshold.

Object innately made of given essence do not get their corresponding status effects. Ie, water is not wet(Holy is expectation - it is sanctified). Instead, the same essence heals it: essence matching the innate one restores the target's essence level.

Getting in contact with essence(for example getting shot with infused ammunition) causes invading essences to accumulate but innate essence is good at protecting itself and it is quickly cleansed. Only after Affliction is applied the invading essence gets a real foothold. That means triggering affliction via small doses is not impossible, but it is unlikely. 

#### Types:
- **Burn** - Continuous fire damage. Consumes target's innate essence to sustain itself. 
- **Wet** - Just a status effect, but enables lots of combo results.
- **Radiant** - More likely to be targeted by who ever already perceives it as enemy. 
- **Charged** - Colliding with other charged object can create spark. As it elevates towards overdrive it stuns the target for N seconds across predefined thresholds. Propagates through **Wet**
- **Sanctified** - Cleanse and prevent all other afflictions; immune to overdrive.
- **Pressurized** - each hit it takes knocks it back along it's movement path, reducing the affliction level
- **Obscured** - Hostile targeting picks it less often, may miss its attacks.
- **Gathering Storm** - Just a status effect; does not have custom overdrive effects; On overdrive turn into storm type. If there are colliding Storm types(any types), combine into single bigger and stronger **Storm Wisp** 
- **Growth** - Consumes and stores target essence. On overdrive, if no custom overdrive is provided: if the target still has more than half of its own essence, spawns a clone. They both reset their Growth and essence level. (ie, to trigger, the target must have gained essence from external sources)

Afflictions without an essence source follow the same logic but have no overdrive:
- **Slow** - Reduces movement speed.
- **Brittle** - Increases damage taken (possibly also lowers the overdrive threshold - TBD).
- **Daze** - The target loses its pathing: it keeps its current motion direction with a random skew and bounces off walls, causing partial crowding and confusion. A target already attacking keeps attacking; a moving target may walk into its target, which counts the same as bumping into a wall. When Daze ends, the target re-paths and retargets from wherever it is.

When Affliction overwhelms the innate essence, target either is destroyed or transforms.

#### Overdrives:
Fire:
- + Wet -> %X to transform into Smoke form
- + Radiant -> invulnerable for N seconds; then is destroyed. 

Water:
- + Burn -> transform into Steam form
- + Radiant -> %X to transform into Holy form
- + Charged -> Electrolysis; splits into swarm of smaller objects. Only for objects with `Splittable` trait.

Light:
- + Wet -> Mirage; is destroyed but turns into N smaller objects. They move in random directions if they have movement capability before fading. Copies don't grant essence.  

Electric:
- + Wet ->  Discharge; is destroyed, triggering nearby Charged.
- + Radiant -> is destroyed; Smite nearest **enemy** within N cells. If no valid targets, repeat search once - for **any** valid target this time.  

Smoke:
- + Charged -> %X to transform into storm form

### Interactions

**Radiant & Obscured** - while both are active they cancel each other out. Still race between each other to overdrive.

# World Phenomena
More complex and unique elements that happen in the world.

- **Mist** - Water essence pressure carried in the air. Drifts and fades over time. Cool blue, low and slowly sinking. Needs to be distinctive from steam. Sources: Humidifier, Drizzle Gun, Water Hose, Fire & Water contact.
- **Fog** - Forms where enough Mist gathers. More durable than Mist: once formed, ongoing sources sustain it far more easily than forming it took. Without sources feeding it, it dissipates. Effect TBD; it must not duplicate **Obscured** and should lean on Water's role as an effect conductor.
- **Crater** -A hollow in the ground that holds whatever fills it. Sources: Cannon impacts (filled with `Tier 2` by the base hooks), Water Hose (fills craters it hits with water). Lifecycle and how contents of different essences mix TBD.
- **Water Wall** - A blob of water plugging a gap between two walls. Masquerades as a wall but is not one and does not affect pathing; wisps pass through it under heavy slow. Source: Deluge. Whether it counts as a wall for any mechanic is TBD.

**Fire & Water** - Fire essence meeting water in the world (Mist, water-filled Craters, Water Walls) produces **Mist**. Steam never forms from such contact; it requires a full **Burn** affliction brewing into an overdrive.

# Towers 

Player, depending on scenario, starts with 5 base tower types. Each has its own distinct identity.
Towers have 2 upgrade lanes:
**Stat shard sockets** - a predefined stat shard slots, per tower type. They grant basic stats like range, attack speed, etc. Accepts any shard tier. 
**Essence shard sockets** - essence shards change a tower in two ways:

**Augmentation** - the tower stays the same type; a socketed `Tier 1` or `Tier 2` shard modifies how it works. Each tower defines its own augmentation slots: how many (possibly none), what each one does, and which essences it accepts. There is no common shape every tower must follow and no slot has to support every essence. **Hooks** are the implementation detail of an augmentation: the points in the tower's mechanic where the socketed essence takes effect.

**Evolution** - a `Tier 3` shard changes the tower into a different type that does something else (e.g. Blaster + Electric → Railgun). The new type brings its own augmentation slots. On evolving, socketed augmentation shards carry over if they fit the new slots; those that don't are returned to the player. An evolved tower can evolve further, so evolutions form a tree per base tower (e.g. Railgun → Overcharged Railgun).


## Tower Blaster
Fast, single target, blaster bullets that aim at general target direction. If target is not hit the bullet flies until it hits something or leaves the map. 

**Stat shard sockets**: Attack Speed, Range, Strength
**Base hooks**: On blaster projectile, every shot, dealing given essence damage. If `Tier 2` and `Tier 1` are present, the projectile starts Afflicted with `Tier 1` instead of dealing its damage.  
**Evolutions**:
- **Electric → Railgun** - The round is accelerated to extreme speed and pierces everything along its path until it leaves the map. `Tier 2` applies on hit. Spray `Tier 1` around. `Tier 1` afflicts `Tier 2` like in base version - having more time to mature. Spraying reduces Affliction level.
	- **Overcharged Railgun** - Railgun + a second `Tier 3` Electric shard (2x `Tier 3` Electric in total), requires special research(name TBD) - whenever bullet hits enemy, the spark links all nearby bullets, spreading outwards. 
- **Fire → Flamethrower** - The fire rate turns into a continuous stream of fire in the target direction. The stream stops at the first wisp it meets and engulfs it, damaging every wisp on that tile. Trades the bullet's unlimited flight for short range. Hooks TBD.
- **Water → Drizzle Gun** - Fires fast droplets that deal little water damage and mostly deliver essence infusions. On hit, a droplet bursts into a small puff of **Mist** that quickly fades (mini AoE). A steady stream into one area builds up Mist toward **Fog**. Hooks TBD.
- **Light → Laser** - The shots turn into one continuous beam of light locked onto the target. The light arrives instantly, never misses, and hits only the target. Hooks TBD.
## Tower Cannon
Slow, massive lobbing projectile that deals massive AoE damage. 

**Stat shard sockets**: Attack Speed, Range, Strength
**Base hooks**: An impact crater, `Tier 1` tiny hooks splashing around the centre, `Tier 2` fills the crater. Expires after N seconds. 
**Evolutions**:
- **Electric → Sky Hammer** - Summons a thunderbolt within range, telegraphed by a small circle that shrinks until the strike lands. The bolt is drawn to **Charged** objects inside the circle. Hooks same as base. Adds a Projectile Count stat shard socket.
- **Fire → Blaze Mortar** - Lobs fireballs that hit hard over a bigger area at the cost of a slower reload: a 3x3 main blast surrounded by a one-cell ring (5x5 in total) that takes 40% of the damage. Hooks TBD.
- **Water → Deluge** - Lobs a huge ball of water splashing a 3x3 area. Creates no crater. The center takes water damage; the outer ring gets essence infusion with brief displacement and slow, as in other water effects. If the center lands in a cell with walls on both opposing sides (either axis; only walls count), the water fits the gap like a blob and forms a temporary **Water Wall**. Mostly a tool for effects: the Water Wall is a potent spot for creating **Mist**. Hooks TBD.
- **Light → Sunlance** - A bulky, massive laser that fires only along the four cardinal directions. It holds its current lane while any target remains in it; otherwise it turns toward the closest occupied lane, preferring adjacent lanes over the opposite one. The beam has a fixed cell range, hits everything in its path, and travels at ground height: it passes over pits (which still count toward its length) and stops at walls and buildings. Hooks TBD.

## Tower Rocket Launcher
Medium reload speed and medium damage to target + reduced AoE damage. Massive range. Launches guided projectile that switches target if current target is destroyed. Has a minimum range limitation.

Baseline hook proposal:
- T2 seeking: Missle prioritises targets afflicted with its T2 type.

**Stat shard sockets**: Attack Speed, Range, Projectile Speed
**Base hooks**: Hit moment: Apply `Tier 2` affliction to direct target. Shower surroundings with `Tier 1` essence damage. 
**Evolutions**:
- **Electric → Lightning Spire** - The launcher becomes a spire that sends a long-range arc of thin lightning, zigzagging across the distance to a far-away target. On hit, the arc chains onward from wisp to wisp. Each jump shortens the distance the next one may cover, while every hop must still cover a minimum distance, so the chain never jumps to a neighbour and makes a few wild hops in the distance instead. Hooks TBD.
- **Fire → Napalm Battery** - Launches a swarm of tiny, lobbed projectiles that blanket target area with napalm(over-time burning ground)
	- Hooks TBD.
- **Water → Water Hose** - Shoots a lobbed stream of water at a far-away target; only the target area is hit. Deals basic water damage, infuses water essence and fills any **Crater** it hits. The stream slowly drags after a moving target during ejection, so fast wisps can outrun it. Leaves small **Mist** pockets along the lob, which sink onto whatever lies beneath. Hooks TBD.
- **Light → Skyflare** - Lobs a ball of light high above a random wisp in range, where it ignites into a falling flare that rains sparks over a 7x7 area. Sparks deal light damage and apply light essence to the tops of all cells they reach, regardless of walls. As the flare comes down the rain closes in on the centre, to 5x5 and then 3x3, so the middle is hit the most. On reaching the ground it bursts over the whole 7x7, and only the wisps caught in that burst get **Daze**. Hooks TBD.


## Tower Emitter
Emits waves spreading in all directions. Deals no damage; applies Brittle effect. When modified beyond base level its main identity is to provide disruptive shockwaves capable injecting enough essence in one shot to instantly turn it into affliction.

**Stat shard sockets**: Attack Speed, Range, Projectile Speed
**Base hooks**: The wave front(`Tier 2`), and fall off (`Tier 1`). Both adding only corresponding essence damage. 
**Evolutions**:
- **Electric → Tesla Coil** - Builds up charge, then releases it as a short discharge of a limited number of arcs. Each arc thrashes through the range for a brief moment, so a few arcs can still sweep across many wisps. Every wisp an arc touches becomes **Charged**. The arcs deal no damage themselves; damage comes from Charged wisps sparking against each other and from its stuns. Adds a Projectile Count stat shard socket, raising the number of arcs.
	- **Charging** - small arcs crawl up the coil's rings, faster and higher as charge builds, while the sphere on top brightens from dim to blue-white, telling the player how close the discharge is.
	- **Discharge** - jagged arcs burst from the sphere and whip erratically around the range, anchored at the coil. The discharge is not instant: the arcs thrash for a moment, then snap off.
	- Without targets, the arcs strike the ground and nearby walls harmlessly, so the rhythm stays visible.
	- Hooks TBD.
- **Fire → Inferno** - Hoards heat and releases it all at once, instantly applying **Burn** to every wisp in range. The flash deals no additional damage; Burn does the work over time.
	- **Charging** - heat haze shimmers inward from the edge of range and the core glows from dull red to bright orange, telling the player how close the release is.
	- **Flash** - a dome of deep orange-red fire covering the whole range appears at full size in a single frame; it never grows from the centre, so nothing reads as travelling. Every wisp inside flares at the same moment. The dome breaks up in place into falling embers and fading heat haze, and the tower drops back to dark, cooling metal.
	- **Feeding** - draws heat out of nearby Fire wisps to charge faster, draining their essence. The flash then heals them, since same essence restores the innate one.
	- Hooks TBD.
- **Water → Tide Bell** - Each pulse is a real water wave rolling outward. It displaces wisps as it passes, briefly slows them, and instantly applies **Wet**. Hooks TBD.
- **Light → Starwell** - When a wisp enters its range, the tower gathers light across the area and releases it into the wisps inside. At discharge, up to 16 wisps nearest the tower absorb the light and become **Radiant**; wisps that leave before discharge escape, rewarding slows and crowd control.
	- **Charging** - the area overexposes rather than being covered by a separate glow: terrain, walls, and buildings inside brighten and lose colour, then sharpen into high-contrast black and white with bright edges as the charge peaks. Wisps inside remain unaffected by the overexposure. Above the area, stars ignite one by one and rise toward the camera, growing larger as they climb; ignition rate and climb speed accelerate near full charge, telegraphing the discharge.
	- **Discharge** - all stars pause for a beat, then streak along curved comet paths into the nearest wisp, with a few stragglers arriving late. Air pinches inward around each receiving wisp as it flares. The drained area briefly darkens below normal brightness before recovering.
	- If no wisps remain in range when the charge finishes (or the tower goes offline mid-charge), the stars sink back down and fade out, and the area returns to normal colour without darkening.
	- Hooks TBD.

## Tower Field
Constant field applying slow effect. When modified beyond base level its main identity is to provide constant essence pressure to speed up Overdrives. 

**Stat shard sockets**: Range, Strength 
**Base hooks**: The boundary, `Tier 2`, spike essence injection into target. `Tier 1`, in range, constant slow injection.
**Evolutions**:
- **Electric → Ionizer** - Ionizes the air in range, applying constant electric essence pressure that slowly builds toward **Charged**. Inside the field, Charged wisps spark from a short distance instead of on contact, as the ionized air carries the arc. Hooks TBD.
	- **Boundary** - an aurora curtain: a shimmering, gently rippling wall of violet-blue light fading to green at the top. Where a wisp crosses it, the curtain flares and ripples outward from that point.
	- **Inside** - the air holds a faint violet-blue glow with fine static motes drifting and occasionally crackling.
	- **Sparks** - when two Charged wisps come within reach, a thin arc snaps between them and flickers out; a crowd inside turns into a visible web of sparks.
- **Fire → Crucible** - A dome of heat that deals no direct damage; everything inside takes fire essence impact.
	- **Enemies** - constant fire essence pressure, building toward **Burn**.
	- **Towers** - a tower with an empty `Tier 1` slot gains an ephemeral Fire `Tier 1` while inside; a tower with `Tier 1` already filled gains extra fire damage instead.
	- **Buildings** - every building inside heats up and overheats, periodically pausing to cool down.
	- **Projectiles** - friendly projectiles passing through the dome come out heated and carry fire to whatever they hit, so towers outside the dome can fire through it without overheating.
	- Hooks TBD.
- **Water → Humidifier** - A rotating dispenser sprays **Mist** around the tower. The mist slowly drifts away from the tower while fading. On its own it only applies water essence pressure; what the mist conducts is TBD, in line with Water's role as an effect conductor.
	- Hooks TBD.
- **Light → Lamp** - A regular field with shining lamp exuding light essence pressure.

## Legendary Towers
Mechanics/details TBD

- **Light | Mirror Array** - Fires a laser up to a mirror drone in the air, which bounces it down onto a single grid cell, frying everything that passes through it when it fires. Massive damage at the cost of manual setup, making it strongest at chokepoints.
	- **Drones** - bought separately and reuse the existing drone logic: they fly to their position and have to return to refuel after some time, coming back automatically afterwards. They fly in the air, out of reach of normal wisps; ways they can be endangered are TBD.
	- **Targeting** - the player selects the grid cell to target and the drone positions itself so the bounced laser hits it. One cell per drone, a single bounce only. The tower may have more than one drone slot, aiming at several cells at once.
	- Hooks TBD.
- **Light | Watchtower** - Shines a big spot of light on the ground that constantly moves through the tower's range, applying light essence pressure to everything it passes over. The spot follows a mechanical sweep, giving the tower a readable rhythm. Other sweep patterns may come from world rule alterations found on the map and/or research. Hooks TBD.

Ideas for future:
- Light & Darkness - Moth Lamp - charms wisps for a while to stay near the lamp
