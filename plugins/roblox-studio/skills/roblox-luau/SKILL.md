---
name: roblox-luau
description: Luau scripting rules for Roblox covering typing, services, client and server boundaries, remotes with server-side validation, DataStoreService, the task library, performance pitfalls and ModuleScript structure. Use when writing, reviewing or debugging any Script, LocalScript or ModuleScript in a Roblox experience.
---

# Roblox Luau

## Where code runs

| Container | Runs on | Put here |
| --- | --- | --- |
| ServerScriptService | server only | game logic, data saving, remote handlers |
| ServerStorage | server only, not replicated | server-only modules and assets |
| ReplicatedStorage | replicated to every client | shared modules, remotes, assets clients need |
| ReplicatedFirst | client, before anything else | loading screen |
| StarterPlayer.StarterPlayerScripts | client, once per player | input, camera, client controllers |
| StarterPlayer.StarterCharacterScripts | copied into the character on every spawn | per-character scripts |
| StarterGui | client, copied into PlayerGui | UI and its LocalScripts |

- Everything replicated can be read and changed locally by an exploiter. Secrets and authority stay on the server.
- A `Script` runs where its `RunContext` says (Legacy, Server, Client). Check it before assuming.
- The client sends intent ("buy item X"). The server decides currency, damage, inventory, cooldowns and any position that matters.

## Idioms

```lua
--!strict
local Players = game:GetService("Players")
local ReplicatedStorage = game:GetService("ReplicatedStorage")

type PlayerData = { coins: number, inventory: { string } }
```

- Get services with `game:GetService("Name")` once at the top of the file, never `game.Players`.
- New files start with `--!strict`. Annotate parameters and returns, and `export type` from modules.
- `local` everything. No globals, no `_G` or `shared` for passing data between scripts.
- Client code uses `:WaitForChild("Name")` for replicated instances. Use `FindFirstChild` and check for nil when something may be absent.
- `inst:IsA("BasePart")` instead of comparing `ClassName`. `typeof(v)` for Roblox types, `type(v)` for primitives.
- Create with `Instance.new("Part")`, set properties, set `Parent` last. Do not pass the parent as second argument.
- Iterate with `for key, value in tbl do`. Interpolate with backticks (`` `Hello {name}` ``).
- The character may not exist yet. Use `player.Character or player.CharacterAdded:Wait()`. Likewise connect `Players.PlayerAdded` and then loop over `Players:GetPlayers()` for players who joined before the script ran.

## task library and events

- `task.wait(n)` replaces `wait(n)`. `task.spawn(f, ...)` replaces `spawn(f)` and `coroutine.wrap(f)()`. `task.delay(n, f, ...)` replaces `delay(n, f)`. `task.cancel(thread)` stops a spawned or delayed thread.
- No polling loops when an event exists. Use `Changed`, `GetPropertyChangedSignal`, `GetAttributeChangedSignal`, `ChildAdded`.
- Keep the connection returned by `:Connect` and call `:Disconnect()` when done. Use `:Once` for single-use handlers. `:Destroy()` disconnects an instance's connections.
- Clear per-player tables in `Players.PlayerRemoving` and destroy the instances you create (`:Destroy()`, `Debris:AddItem`), or they leak.

## Remotes need server-side validation

```lua
local buyItem = ReplicatedStorage.Remotes.BuyItem
local lastCall: { [Player]: number } = {}

buyItem.OnServerEvent:Connect(function(player: Player, itemId: unknown)
	local now = os.clock()
	if now - (lastCall[player] or 0) < 0.5 then return end   -- rate limit
	lastCall[player] = now
	if typeof(itemId) ~= "string" then return end            -- type check
	local item = Catalog[itemId]                              -- server-side lookup
	local data = Sessions[player]
	if not item or not data or data.coins < item.price then return end
	data.coins -= item.price
	table.insert(data.inventory, itemId)
end)
```

- The first argument (`player`) comes from the engine. Never accept a player, UserId, price, damage or reward amount from the client.
- Check every argument. Use `typeof`, require numbers to be finite and in range (`n == n` rejects NaN), limit string length, and require instances to be non-nil, of the right class and owned by or near the player.
- Check game state on the server (cooldown, distance to the target, enough currency, alive).
- Never call `InvokeClient` from the server. A client can make it hang or error. Use a RemoteEvent for server to client. `OnServerInvoke` must always return, so wrap risky work in `pcall`.
- Use UnreliableRemoteEvent for frequent cosmetic updates. Do not fire remotes every frame with large payloads.

## DataStoreService

```lua
local store = game:GetService("DataStoreService"):GetDataStore("PlayerData_v1")
local function retry(attempts: number, fn: () -> any): (boolean, any)
	local ok, result
	for attempt = 1, attempts do
		ok, result = pcall(fn)
		if ok then break end
		task.wait(2 ^ attempt)
	end
	return ok, result
end
```

- Every DataStore call yields and can throw. Always `pcall` and retry with backoff, as in `retry(3, function() return store:GetAsync(key) end)`.
- If loading fails, do not hand out default data and save it later, because that overwrites the real data. Kick the player or mark the session as not loaded and never save it.
- Use `UpdateAsync` when the new value depends on the old one. `SetAsync` overwrites blindly.
- Session locking basics. On load, `UpdateAsync` writes a lock such as `{ jobId = game.JobId, time = os.time() }` into the data. If another server's lock is present and recent, return `nil` from the transform (this cancels the write) and do not load. Refresh the lock on autosave and clear it on the final save. If the project already uses ProfileStore or ProfileService, use that instead of writing your own.
- Save on `PlayerRemoving` and for all remaining players in `game:BindToClose` (about 30 seconds available). Autosave every few minutes, not on every change.
- Key by `player.UserId`, never by name. Store plain tables of numbers, strings and booleans, and convert Vector3, Color3 and Instances first.
- In Studio, DataStores need a published place with "Enable Studio Access to API Services" turned on.

## Performance pitfalls

- One loop over many objects (CollectionService tags) instead of one script with its own loop per object.
- No heavy work in `RunService.Heartbeat` or `RenderStepped`. Do not call `GetDescendants()` or long `FindFirstChild` chains every frame. Cache references.
- `Touched` fires many times per contact, so debounce per player.
- Anchor static parts. Set `CanCollide`, `CanTouch` and `CanQuery` to false on decoration.
- Use `workspace:Raycast` with `RaycastParams` and `GetPartBoundsInBox` with `OverlapParams`. Avoid deprecated `FindPartOnRay` and `Region3` queries.
- Run tweens and effects on the client and replicate only the state change.

## ModuleScript structure

```lua
local Inventory = {}
Inventory.__index = Inventory
export type Inventory = typeof(setmetatable({} :: { items: { string }, capacity: number }, Inventory))

function Inventory.new(capacity: number): Inventory
	local self = { items = {} :: { string }, capacity = capacity }
	return setmetatable(self, Inventory)
end

function Inventory.add(self: Inventory, itemId: string): boolean
	if #self.items >= self.capacity then return false end
	table.insert(self.items, itemId)
	return true
end

return Inventory
```

- A module returns exactly one value and runs once per side. The server and each client get separate copies with separate state.
- No yielding at the top level of a module. A slow `require` blocks every script that requires it.
- Avoid circular requires. Move shared types and constants to a third module or pass dependencies in through an `init` function.
- Prefer one bootstrap Script and one bootstrap LocalScript that require modules over many independent scripts.
