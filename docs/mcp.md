# Let an AI agent control Patch (MCP)

Patch has an MCP server. Any agent that speaks the Model Context Protocol
(Claude Code, Codex and others) can see what Patch is doing and control it:

> Send Chromium to AUX 1, duck the music when I talk, and record it.

It works on the Patch that is running, with or without its windows open.

## Set it up

Patch changes nothing in your agent's settings. Add it yourself, once:

**Claude Code**

```sh
claude mcp add --scope user patch -- omarchy-patch mcp
```

**Codex**

```sh
codex mcp add patch -- omarchy-patch mcp
```

**Any other agent**: a stdio server with the command `omarchy-patch` and the
argument `mcp`. If the agent does not find the command, use its full path
(`~/.local/bin/omarchy-patch`, written out).

Start a new session of the agent after adding it. To remove it:
`claude mcp remove patch` or `codex mcp remove patch`.

**The Claude app** (iPhone, Android, claude.ai) cannot start a program on
your computer. It needs an address: see [below](#the-claude-app-on-your-phone).

The agent starts the server and talks to it directly. There is no network
port, and nothing runs while no agent is connected (the Claude app is the
exception, only if you set it up).

## The Claude app on your phone

This is off until you set it up. It makes a login page for Patch reachable
from the internet, and it works while your computer is on.

Claude's servers have to reach Patch, on an HTTPS address of yours. A tunnel
gives you one without opening a port on your router. Everyone uses their own
address and their own login; nothing goes through Patch's makers.

### 1. Get an address

It must be on the usual port, 443: Claude accepts no other. Choose one:

**Tailscale Funnel** (free, no domain needed):

1. [Install Tailscale](https://tailscale.com/download) and run
   `sudo tailscale up`.
2. Run `sudo tailscale funnel --bg 8127`. The first time it shows a link where
   you allow Funnel for your account.
3. It prints your address, such as `https://desktop.tail1234.ts.net`.

A Funnel makes everything served on that port public. If `tailscale serve
status` already shows something on your address, use Cloudflare instead.

**Cloudflare Tunnel** (free, for a domain you have at Cloudflare):

1. Install `cloudflared` (Arch and Omarchy: `sudo pacman -S cloudflared`;
   others: [Cloudflare's downloads](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/)).
2. With your own name in place of `patch.example.com`:

   ```sh
   cloudflared tunnel login
   cloudflared tunnel create patch
   cloudflared tunnel route dns patch patch.example.com
   cloudflared tunnel run --url http://127.0.0.1:8127 patch
   ```

   The last command runs until you stop it. To keep it running after a
   restart, see [Run as a service](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/do-more-with-tunnels/local-management/as-a-service/).

### 2. Switch it on in Patch

```sh
omarchy-patch mcp remote on https://patch.example.com
```

It runs in the background from now on, also after a restart, and prints the
address for Claude: yours with `/mcp` at the end.

### 3. Add it to Claude

1. On [claude.ai](https://claude.ai), open the connectors page in Settings and
   add a custom connector with that address. Sign in with OAuth and automatic
   registration (DCR). Claude's free plan has room for one custom connector.
2. Press **Connect**. A page of Patch asks for a code.
3. On your computer, run `omarchy-patch mcp remote code` and type the code on
   that page. It works once, for 10 minutes.
4. In the Claude app on your phone, with the same account, start a chat and
   switch **Patch** on under connectors. Ask: "What is Patch doing right now?"

### Stop it

`omarchy-patch mcp remote forget` logs the app out at once.
`omarchy-patch mcp remote off` does that and switches it off. Then stop the
tunnel: `sudo tailscale funnel --https=443 off`, or stop `cloudflared`.

### What is different on the phone

* **No microphone.** `set_microphone` and `set_ducking` do not exist there:
  away from the computer, you would not see it open.
* **Questions still appear on this computer's screen.** Away from it, what
  needs your yes is refused: ending a set or a recording you started, for
  example. What Claude started, it may stop.
* **Only Claude gets in.** A login is only ever handed to Claude's own
  address, and only with a code from this computer. Without a code waiting,
  nothing typed on the page works. After ten wrong tries the code is dead.
* **You see a login.** Patch shows a notification when the app is connected.
* Patch keeps no codes or tokens, only their hashes, in
  `~/.config/omarchy-patch/mcp-remote`. A login not used for 60 days ends.
* What Claude reads from Patch (track titles, applications, device names)
  goes to Anthropic, as in any chat. The provider of your tunnel can see it
  too.

## Try it

Do this in a new session of your agent, with Patch running. Ask in your own
words; these are examples.

1. **Look.** "What is Patch doing right now?" The answer names your decks,
   strips and microphones. Nothing changes.
2. **Change one thing.** Play something in Chromium, then: "Send Chromium to
   AUX 1 in Patch, and check that it worked." The AUX 1 send opens on the
   Chromium strip in the Mixer. "Take it off AUX 1 again" undoes it.
3. **Duck.** Put on headphones, and unmute your microphone in **Mic**
   yourself: the agent can't. Then: "Duck the music when I talk." Choose
   **Allow** on your screen. A "Microphone open" notice stays there while the
   microphone is open. Talk: the music goes down, and comes back about a
   second after you stop.
4. **Record.** "Put my microphone in the mix and record it." Say something,
   then: "Stop recording." The agent tells you where the file is.
5. **Stop it yourself.** Press **Close microphone** in the notice, or quit the
   agent. The microphone closes and the ducking ends, either way.

To check only that the agent is connected: `/mcp` in Claude Code, or
`codex mcp list` for Codex, shows `patch`.

## What an agent can do

| Tool | Does | Asks you first |
|---|---|---|
| `get_state` | Decks, Auto Mix, mixer, microphones, ducking, recording, whether a broadcast runs | never |
| `list_collections` | The collections in your library | never |
| `set_level` | A strip's level, mute or unmute. Master stays at 0 dB and only supports mute or unmute. Up by at most 12 dB per call. A microphone only down or muted | never |
| `set_send` | Send a strip to AUX 1, AUX 2, FX 1 or FX 2, or stop sending it. Not a microphone | never |
| `set_microphone` | A microphone in the mix, or out of it | to put one in |
| `set_ducking` | The music goes down while you talk | if that microphone is closed |
| `start_recording` | Record the program, AUX 1 or AUX 2 | never |
| `stop_recording` | Finish the recording | if the agent did not start it |
| `auto_mix` | Start, pause, resume or stop an Auto Mix set | see below |

It cannot go live on a broadcast, delete anything, quit Patch, change your
outputs, or touch the decks, EQ, plugins and settings.

## The safety rules

Patch enforces these itself. They do not depend on the agent asking you.

* **A microphone closes with the agent.** A microphone an agent opens, for the
  mix or for ducking, stays open only while that agent is connected. When the
  agent quits, crashes or is killed, the audio engine closes the microphone and
  ends the ducking. An update of Patch closes it too, and it is never saved as
  your setting.
* **You see it, and you can stop it.** While an agent has a microphone open,
  a notice stays on your screen: "Microphone open", with **Close microphone**.
  No notice, no microphone: if Patch cannot show it, or it goes away, the
  microphone closes. An agent has at most one open.
* **Your mute is final.** An agent cannot unmute a microphone, turn it up or
  send it to a bus. The engine refuses it.
* **You answer on your screen.** When something needs your permission, Patch
  shows a notification with **Allow** and **Don't allow**. The agent cannot
  answer it. No answer means no, and so does closing the notification. The
  question waits 45 seconds at most; Omarchy takes it away after 30. With Do
  Not Disturb on you may not see it; then the answer is also no. A refused
  question is not repeated for a minute.
* **Each permission is for one action.** Nothing is remembered as "always".
* **Auto Mix.** An agent may start a set when nothing plays on the decks, and
  pause one. A set you paused stays paused: the agent needs your permission to
  resume it, and it cannot start another over it. It also needs your
  permission to stop a set it did not start, or to start one while a deck
  is playing.
* **The same checks as everyone.** Each change is an ordinary Patch command,
  checked by the audio engine and marked as coming from an agent. The engine
  accepts only the commands in the table from agents, and notes each one in
  `~/.local/state/omarchy-patch/ai.log` (`agent: …`).
* **Names are data.** Track titles, artists and application names come from
  files and other programs. Patch removes hidden and control characters from
  them, shortens them, and tells the agent not to treat them as instructions.

An agent that can also run commands in your terminal can use
`omarchy-patch` there, like you can. These rules cover the MCP server, not
the terminal; that is your agent's own permission setting.

## Ducking

Ducking turns down everything except the microphones while you talk: by 14 dB
unless set otherwise, within a syllable, and back up about a second after the
last word. The faders do not move. You can use it without an agent:

```sh
omarchy-patch duck on            # listens to Mic 1
omarchy-patch duck on mic-2 20   # another microphone, 20 dB down
omarchy-patch duck off
```

* It needs a microphone lane in Patch, unmuted (a lane you just added starts
  muted). That microphone stays open while ducking is on, also when it is not
  in the mix.
* To record your voice as well as the ducked music, the microphone must be in
  the mix. Otherwise the recording has the music only.
* AUX sends are taken before the fader unless you change that, so ducking does
  not change them.
* With loudspeakers near the microphone, loud music can count as talking. Use
  headphones or a higher threshold.
* It is off again after the audio engine restarts. An update keeps it on if
  you switched it on yourself; an agent's ducking ends with the agent. An
  agent may set the depth of ducking you switched on; it stays yours.

`omarchy-patch aux Chromium aux1 0` sets a send from the terminal, and
`omarchy-patch aux Chromium aux1 off` removes it.

## If it does not work

* **The agent does not know Patch**: start a new session of it, and check that
  `patch` is in its list (`claude mcp list`, `codex mcp list`).
* **Nothing ducks**: the microphone is muted, or you speak below the
  threshold. Unmute it in **Mic**, or ask for a lower threshold.
* **"Microphone open" is still there after the agent was force-killed**: the
  microphone is closed; close the notice. `get_state`, or the Mic window,
  shows it.
* **The Claude app cannot connect**: open `https://<your address>/mcp` in a
  browser. "log in first" is right. An error of the tunnel means it does not
  lead to `127.0.0.1:8127`; if nothing answers there, see
  `systemctl --user status patch-mcp-remote`.
* **"Patch's engine is not running"**: open Patch. The server does not start it.
* **"The Patch engine that is running is older than this server"**: run
  `omarchy-patch engine upgrade`.
* **AUX cannot be recorded**: AUX 1 and 2 exist while Patch is the system's
  audio output (choose Patch in the bar's audio menu).
