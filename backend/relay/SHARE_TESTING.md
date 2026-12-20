# Testing a share between two PCs

This is for two people, each on their own PC, who want to send a collection, a
RepoView or a WebView from one EDMS to the other. The file goes straight from one
PC to the other; the signaling server only helps the two PCs find each other.

Call the two people **sender** and **receiver**. Both do the setup; then they
follow their own part.

## What you need

- Windows with **Docker Desktop** running, and this repo on the branch
  `backend/share-rooms` (`git checkout backend/share-rooms`, then `git pull`).
- Both PCs on the **same Wi-Fi or network** for a direct transfer. On different
  networks the share still works through TURN, only slower.
- The **server address** from the person running the signaling server
  (it looks like `ws://1.2.3.4:8090`). It changes whenever that server is
  restarted, so ask for it on the day.
- An item to send: a collection, RepoView or WebView that exists in the sender's
  EDMS. You need its name.

## 1. Setup (both people, once per PC)

Open PowerShell in the repo folder. If the repo has a folder inside a folder
(`edms\edms`), you want the inner one, the one that has `init` in it:

```powershell
cd path\to\edms
```

Start EDMS and the Relay:

```powershell
.\init\start-direct.ps1
```

It finds your PC's network address, opens the firewall port, builds, starts
Docker and waits for the Relay. The first run takes a few minutes. At the end it
says `Relay is up (ok)`.

If the script is refused, allow scripts in this window and run it again:

```powershell
Set-ExecutionPolicy -Scope Process -ExecutionPolicy Bypass
```

If it prints a yellow warning about the firewall, see "Run as administrator"
below.

Check it yourself:

```powershell
Invoke-RestMethod http://localhost:3001/health
```

It should print `ok`.

## 2. Store the server address (both people, in every new PowerShell window)

```powershell
$srv = "ws://PUT-THE-ADDRESS-HERE:8090"
```

Replace the part in capitals with the address you were given. It ends in `:8090`
and **nothing after that** (no `/ws`). Check it:

```powershell
$srv
```

The variable only lives in this window. Open a new window and you set it again.

## 3. Sender: start the share

Use the name of an item that exists in your EDMS, and its type: `collection`,
`repo` or `webview`.

```powershell
$r = Invoke-RestMethod -Method Post -Uri http://localhost:3001/rooms/send -ContentType "application/json" -Body (@{type="collection"; name="MY-COLLECTION"; server=$srv; relay_only=$false} | ConvertTo-Json)
$r.room
```

It prints a **room name**. Give it to the receiver privately (a direct message,
not a group). Anyone who has it can join, so don't post it anywhere public.

The Relay now waits up to 15 minutes for the receiver.

## 4. Receiver: join

```powershell
$body = @{ room = "PUT-THE-ROOM-HERE"; server = $srv; relay_only = $false } | ConvertTo-Json
```

```powershell
Invoke-RestMethod -Method Post -Uri http://localhost:3001/rooms/join -ContentType "application/json" -Body $body
```

Typing in the room is your agreement to receive. Nothing arrives until the
sender confirms the code (next step), and what arrives is **not** imported by
itself.

## 5. Both: compare the 8-digit code

```powershell
(Invoke-RestMethod http://localhost:3001/rooms).shares[0] | Format-List stage, code, error
```

`stage` should say `comparing`. Both people read out their `code` (by voice or
chat). **It must be exactly the same.** If it differs, someone else may be in
the middle: the sender cancels (see "Stop a share") and nothing is sent.

## 6. Sender: confirm

Only when the codes match:

```powershell
$id = (Invoke-RestMethod http://localhost:3001/rooms).shares[0].share_id
Invoke-RestMethod -Method Post -Uri "http://localhost:3001/rooms/$id/confirm" -ContentType "application/json" -Body "{}"
```

## 7. Both: wait until it is done

```powershell
(Invoke-RestMethod http://localhost:3001/rooms).shares[0] | Format-List stage, error
```

Run it again until `stage` says `done` (or `failed`, with the reason in `error`).
The receiver's zip is now in EDMS's import folder; import it from EDMS when you
want it. The share log of each EDMS records the outcome (the room name is never
logged):

```powershell
(Invoke-RestMethod http://localhost:3000/share/audit).events[0] | Format-List
```

## 8. Was it direct? (both, optional)

```powershell
docker logs hashedtokens-edms-relay 2>&1 | Select-String "path:" | Select-Object -Last 1
```

- `Host`, `Srflx` or `Prflx` on both sides: the two PCs talked **directly**.
- `Relay` on either side: it went through the TURN server. It works, but it is
  slower (about a quarter of the speed in our tests). See the checks below.

For a speed number, the receiver can run:

```powershell
$d = (Invoke-RestMethod http://localhost:3000/share/audit).events[0].details
"{0:N0} bytes in {1:N1} s = {2:N0} KB/s" -f $d.bytes, $d.seconds, ($d.bytes/$d.seconds/1000)
```

## Run as administrator

`start-direct.ps1` adds one Windows firewall rule (inbound UDP 50000) the first
time. That needs an administrator window. In a normal window the script prints a
yellow warning and carries on. On the PCs we tried, the transfer was direct even
before the rule existed, but that may not hold everywhere. **If your `path:` line
says `Relay` and you saw that warning, do this once:**

1. Click **Start**, type `PowerShell`.
2. Right-click **Windows PowerShell**, choose **Run as administrator**, click
   **Yes**. The title starts with "Administrator:".
3. Go to the repo and run the script again:

```powershell
cd path\to\edms
```

```powershell
.\init\start-direct.ps1
```

Check the rule is there:

```powershell
Get-NetFirewallRule -DisplayName "EDMS Relay UDP 50000" | Select-Object DisplayName, Enabled, Direction, Action
```

It should show `True`, `Inbound`, `Allow`. After that a normal window is enough.

## Stop a share

Either person, if something is stuck or the codes differ:

```powershell
$id = (Invoke-RestMethod http://localhost:3001/rooms).shares[0].share_id
Invoke-RestMethod -Method Post -Uri "http://localhost:3001/rooms/$id/cancel" -ContentType "application/json" -Body "{}"
```

Wait a few seconds, then check it is idle (`False`) before starting another:

```powershell
(Invoke-RestMethod http://localhost:3001/rooms).busy
```

If it stays `True`, restart the Relay. It keeps no data, so nothing is lost:

```powershell
docker restart hashedtokens-edms-relay
```

## If something goes wrong

| What you see | Why, and what to do |
|---|---|
| `another share is still going` | The Relay does one share at a time. Stop the old one (above). |
| `cannot be run` / scripts disabled | Run the `Set-ExecutionPolicy` line from the setup, then the script again. |
| `Could not find ... docker-compose.yml` | You are one folder too high or low. `cd` to the folder that contains `init`. |
| The share fails at once, or the server cannot be reached | Check `$srv`: `ws://`, the address, `:8090`, nothing after it. Ask for the address again: it changes when the server restarts. |
| `room is full` | Two PCs are already in that room, or the room name is wrong. The sender makes a new share. |
| Stuck on `waiting` | The receiver has not joined, or has the wrong room or server. The sender waits 15 minutes, then it times out. |
| Codes differ | Do not confirm. Cancel, and start again. |
| `path:` says `Relay` | Not direct. Check: both PCs on the same network; the script said `Relay is up` on both; the firewall rule exists (see "Run as administrator"); `docker port hashedtokens-edms-relay` lists `50000/udp`. |
| Slow | Through TURN about 0.5 to 0.7 MB/s; direct in Docker about 1.7 to 2.4 MB/s. A busy Wi-Fi changes the numbers. |
| `$srv` is empty | You are in a new window. Set it again (step 2). |

## When you are done

```powershell
.\init\start-direct.ps1 -Down
```

Close the PowerShell windows (the server address and room names only live there).
