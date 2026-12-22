#!/usr/bin/env python3
"""An agent over MCP on the real engine: send an application to AUX 1, duck
the music while somebody talks, record it. And the microphone it opened closes
with it, however it ends.

Everything runs on a private PipeWire graph with null devices: the desktop's
sound, its microphones and its notifications are out of reach."""
import array, json, math, os, signal, socket, struct, subprocess, sys, tempfile, time, wave
from pathlib import Path

if os.environ.get('PATCH_TEST_NS') != '1':
    os.execvp('unshare', ['unshare', '--user', '--map-root-user', '--mount', '--mount-proc', '--pid', '--fork', '--kill-child', 'env', 'PATCH_TEST_NS=1', sys.executable, *sys.argv])
binary = Path(sys.argv[1] if len(sys.argv) > 1 else 'target/release/omarchy-patch').resolve()
POLICY = '''wireplumber.profiles = { agent-test = { inherits = [ base ]
  metadata.sm-settings = required  metadata.sm-objects = required  policy.standard = required
  hardware.audio = disabled  hardware.bluetooth = disabled  hardware.video-capture = disabled
  monitor.alsa = disabled  monitor.alsa-midi = disabled  monitor.bluez = disabled  monitor.bluez-midi = disabled
  monitor.v4l2 = disabled  monitor.libcamera = disabled  support.dbus = disabled
  support.portal-permissionstore = disabled  script.client.access-portal = disabled } }'''


def wait(predicate, what, seconds=15):
    deadline = time.monotonic() + seconds
    while not (result := predicate()):
        assert time.monotonic() < deadline, what
        time.sleep(.05)
    return result


def tone(path, seconds, at):
    with wave.open(str(path), 'wb') as w:
        w.setparams((1, 2, 48000, 0, 'NONE', ''))
        w.writeframes(b''.join(struct.pack('<h', int(32767 * at(i / 48000))) for i in range(int(seconds * 48000))))


with tempfile.TemporaryDirectory(prefix='patch-agent-mic-') as tmp:
    root = Path(tmp)
    runtime = root / 'run'
    runtime.mkdir(mode=0o700)
    (root / 'home').mkdir()
    (root / 'config/omarchy-patch').mkdir(parents=True)
    (root / 'config/omarchy-patch/setup.toml').write_text('system_audio = true\ndj = true\nstart_with_session = false\nbar = false\nthemes = false\n')
    (root / 'config/wireplumber/wireplumber.conf.d').mkdir(parents=True)
    (root / 'config/wireplumber/wireplumber.conf.d/90-agent-test.conf').write_text(POLICY)
    stub = root / 'notify-send'
    stub.write_text('#!/bin/sh\ncase "$*" in *--replace-id*) exit 0;; *--print-id*) echo 7; exec sleep 600;; esac\necho allow\n')
    stub.chmod(0o755)
    subprocess.run(['mount', '--bind', str(stub), '/usr/bin/notify-send'], check=True)
    env = dict(os.environ, HOME=str(root / 'home'), XDG_RUNTIME_DIR=str(runtime), PIPEWIRE_RUNTIME_DIR=str(runtime),
               XDG_CONFIG_HOME=str(root / 'config'), XDG_STATE_HOME=str(root / 'state'), XDG_CACHE_HOME=str(root / 'cache'),
               XDG_DATA_HOME=str(root / 'data'), PULSE_SERVER=f'unix:{runtime}/pulse/native',
               DBUS_SESSION_BUS_ADDRESS=f'unix:path={root}/no-bus')
    for key in ('PIPEWIRE_REMOTE', 'PIPEWIRE_CONFIG_DIR', 'PULSE_RUNTIME_PATH'):
        env.pop(key, None)
    children = []

    def start(*args):
        children.append(subprocess.Popen(args, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        return children[-1]

    def run(*args):
        return subprocess.run(args, env=env, timeout=30, capture_output=True, text=True).stdout

    def engine(**req):
        with socket.socket(socket.AF_UNIX) as s:
            s.settimeout(30)
            s.connect(str(runtime / 'omarchy-patch/engine.sock'))
            s.sendall((json.dumps(req) + '\n').encode())
            return json.loads(s.makefile().readline())

    status = lambda: engine(op='status')['ok']
    lane = lambda: status()['mics'][0]
    linked = lambda: 'test-mic:capture' in run('pw-link', '-l', 'patch.engine')
    agent_says = lambda **c: engine(op='command', origin='agent', command=c)

    class Agent:
        def __init__(self):
            self.p = subprocess.Popen([str(binary), 'mcp'], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
            children.append(self.p)

        def call(self, tool, **args):
            self.p.stdin.write(json.dumps({'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call', 'params': {'name': tool, 'arguments': args}}) + '\n')
            self.p.stdin.flush()
            return json.loads(self.p.stdout.readline())['result']['structuredContent']

    try:
        start('pipewire')
        wait(lambda: (runtime / 'pipewire-0').exists(), 'pipewire')
        start('pipewire-pulse')
        wait(lambda: (runtime / 'pulse/native').exists(), 'pipewire-pulse')
        start('wireplumber', '--profile=agent-test')
        wait(lambda: 'default' in run('pw-metadata', '-l'), 'wireplumber')
        run('pactl', 'load-module', 'module-null-sink', 'sink_name=alsa_output.test', 'channels=2', 'rate=48000')
        run('pactl', 'load-module', 'module-null-sink', 'sink_name=test-mic', 'media.class=Audio/Source/Virtual', 'channel_map=mono', 'rate=48000')
        run('pactl', 'set-default-sink', 'alsa_output.test')
        start(str(binary), 'engine')
        wait(lambda: (runtime / 'omarchy-patch/engine.sock').exists() and status()['linked'], 'engine')
        wait(lambda: run('pactl', 'get-default-sink').strip() == 'patch', 'Patch is the output')
        # The internal Program mix is unity even for commands that bypass the UI.
        for reply in (engine(op='master', db=-26), engine(op='fade', db=-26, ms=0),
                      agent_says(op='mixer.set_gain', strip='master', db=-26)):
            assert 'err' in reply, reply
        assert status()['master_db'] == 0
        assert 'ok' in engine(op='master', mute=True)
        assert status()['master_mute']
        assert 'ok' in engine(op='master', mute=False)
        assert not status()['master_mute']
        tone(root / 'music.wav', 2, lambda t: .2 * math.sin(2 * math.pi * 440 * t))
        tone(root / 'talk.wav', 4, lambda t: .3 * math.sin(2 * math.pi * 200 * t) if t < 2 else 0)
        start('mpv', '--no-config', '--no-video', '--ao=pipewire', '--audio-device=pipewire/patch', '--audio-client-name=Chromium', '--loop-file=inf', str(root / 'music.wav'))
        start('sh', '-c', f'while :; do pw-cat -p --target 0 -P "{{ node.name = talker node.autoconnect = false }}" {root}/talk.wav; done')
        assert 'ok' in engine(op='mic', channel='mic-1', source='test-mic', monitor=False)
        engine(op='voice', channel='mic-1', on=False)
        engine(op='mute', channel='mic-1', muted=False)
        apps = lambda: engine(op='eq_apps')['ok']
        key = wait(lambda: next((k for k, n in apps()['labels'].items() if n.startswith('Chromium') and k in apps()['assigned']), None), 'Chromium has a strip')
        chromium = apps()['assigned'][key]

        def talk():  # the talker's port comes back with every loop
            subprocess.run(['pw-link', 'talker:output_MONO', 'test-mic:input_MONO'], env=env, capture_output=True)
            return True

        # Without a connection that ends with the agent, the engine opens nothing.
        assert 'stays connected' in agent_says(op='mic.monitor', mic='mic-1', on=True)['err']
        assert 'stays connected' in agent_says(op='mixer.duck', on=True, mic='mic-1')['err']
        assert not linked() and not lane()['monitor']

        # The goal, and the state read back.
        a = Agent()
        apps_now = a.call('set_send', strip='Chromium', bus='aux1', level_db=0)['mixer']['applications']
        assert [x['channel'] for x in apps_now if 'aux1' in x['sends']] == [chromium], apps_now
        assert a.call('set_microphone', mic='mic-1', in_the_mix=True)['microphones'][0]['in_the_mix']
        assert a.call('set_ducking', on=True, mic='mic-1')['ducking']['on']
        assert a.call('start_recording')['recording']['on']
        wait(linked, 'the microphone is open')
        assert wait(lambda: talk() and (d := status()['duck'])['talking'] and d['gain_db'] < -13.9 and d, 'ducks')
        faders = {c['name']: c['gain_db'] for c in status()['channels']}
        assert abs(faders[chromium]) < .01, 'the fader stays where it was'
        wait(lambda: not (d := status()['duck'])['talking'] and d['gain_db'] == 0, 'and comes back')
        for _ in range(60):
            talk()
            time.sleep(.1)
        state = a.call('get_state')
        assert state['ducking']['on'] and state['recording']['on'] and state['microphones'][0]['open'], state
        take = a.call('stop_recording')['saved']['file']
        assert str(root) in take, take
        with wave.open(take) as w:
            raw, width = w.readframes(w.getnframes()), w.getsampwidth() * w.getnchannels()
        left = [int.from_bytes(raw[i:i + 3], 'little', signed=True) / (1 << 23) for i in range(0, len(raw), width)]

        def level(x, f):
            re = sum(v * math.cos(2 * math.pi * f * i / 48000) for i, v in enumerate(x))
            im = sum(v * math.sin(2 * math.pi * f * i / 48000) for i, v in enumerate(x))
            return 20 * math.log10(2 * math.hypot(re, im) / len(x) + 1e-9)
        music = [level(left[i:i + 4800], 440) for i in range(0, len(left) - 4800, 4800)]
        voice = [level(left[i:i + 4800], 200) for i in range(0, len(left) - 4800, 4800)]
        loud, ducked = max(music), min(m for m, v in zip(music, voice) if v > -20)
        assert 13 < loud - ducked < 15, (loud, ducked)

        # The user's mute and fader are final.
        engine(op='mute', channel='mic-1', muted=True)
        assert 'cannot unmute' in a.call('set_level', strip='mic-1', muted=False)['error']
        assert 'cannot send' in a.call('set_send', strip='MIC-1', bus='aux2', level_db=0)['error']
        engine(op='gain', channel='mic-1', db=-40)
        assert 'cannot turn a microphone up' in a.call('set_level', strip='mic-1', level_db=-30)['error']
        engine(op='mute', channel='mic-1', muted=False)

        # Killed: the microphone closes and the music is let go.
        saved = root / 'state/omarchy-patch/mics.json'
        assert not json.loads(saved.read_text())['mic-1']['monitor'], 'an agent never changes the saved setting'
        a.p.send_signal(signal.SIGKILL)
        wait(lambda: not linked() and not lane()['monitor'] and not status()['duck']['on'], 'closed with its agent', 3)

        # The user takes it out of the mix: the agent's hold is over.
        a = Agent()
        a.call('set_microphone', mic='mic-1', in_the_mix=True)
        engine(op='mic_monitor', channel='mic-1', on=False)
        time.sleep(1)
        assert 'stays connected' in agent_says(op='mic.monitor', mic='mic-1', on=True)['err']
        # What the user opened stays open when an agent leaves.
        engine(op='mic_monitor', channel='mic-1', on=True)
        a.call('set_microphone', mic='mic-1', in_the_mix=True)
        a.p.stdin.close()
        a.p.wait(timeout=5)
        time.sleep(1)
        assert lane()['monitor']
        engine(op='mic_monitor', channel='mic-1', on=False)

        # Nor does ducking the user switched on end with an agent that set its depth.
        engine(op='duck', on=True, mic='mic-1')
        a = Agent()
        assert a.call('set_ducking', on=True, depth_db=20)['ducking']['depth_db'] == 20
        a.p.kill()
        time.sleep(1)
        assert status()['duck']['on'] and status()['duck']['depth_db'] == 20
        engine(op='duck', on=False)

        # Killed at any moment while the microphone opens: never left open.
        for n in range(24):
            a = Agent()
            a.p.stdin.write(json.dumps({'jsonrpc': '2.0', 'id': 99, 'method': 'tools/call', 'params': {
                'name': 'set_microphone', 'arguments': {'mic': 'mic-1', 'in_the_mix': True}}}) + '\n')
            a.p.stdin.flush()
            time.sleep(n * .008)
            a.p.kill()
            a.p.wait()
            time.sleep(.15)
            wait(lambda: not lane()['monitor'], f'left open when killed at {n * 8} ms', 3)
            time.sleep(.1)
            assert not lane()['monitor'], n

        # An engine update does not carry an agent's microphone along.
        a = Agent()
        a.call('set_microphone', mic='mic-1', in_the_mix=True)
        a.call('set_ducking', on=True, mic='mic-1')
        old = status()['pid']
        up = subprocess.run([str(binary), 'engine', 'upgrade', '--force'], env=env, timeout=60, capture_output=True, text=True)
        assert status()['pid'] != old, up
        wait(lambda: not lane()['monitor'] and not status()['duck']['on'], 'closed at the update', 3)
        assert a.call('get_state')['mixer']['applications'], 'the agent goes on with the new engine'
        engine(op='quit')
        print(f'PASS: send, duck ({loud - ducked:.1f} dB in the take), record; the microphone closes with its agent, at an update and at the user\'s hand')
    finally:
        for child in reversed(children):
            child.kill()
            child.wait()
        subprocess.run(['umount', '/usr/bin/notify-send'])
