#!/usr/bin/env python3
"""The MCP server for the Claude app, as Claude talks to it: registration, the
login page, tokens, calls. Against a mock engine: no PipeWire, no sound, no
network beyond 127.0.0.1, and no microphone to be had."""
import base64, hashlib, http.client, json, os, re, shutil, socket, subprocess, sys, tempfile, threading, time
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlparse

binary = Path(sys.argv[1] if len(sys.argv) > 1 else 'target/release/omarchy-patch').resolve()
if os.environ.get('PATCH_TEST_NS') != '1':
    os.execvp('unshare', ['unshare', '--user', '--map-root-user', '--mount', 'env', 'PATCH_TEST_NS=1', sys.executable, *sys.argv])

HOST, CALLBACK = 'patch.example.com', 'https://claude.ai/api/mcp/auth_callback'
BASE = f'https://{HOST}'
commands = []


def engine(path):
    listener = socket.socket(socket.AF_UNIX)
    listener.bind(str(path))
    listener.listen()
    gain = {'v': 0.0}

    def answer(req):
        op = req['op']
        if op == 'status':
            return {'version': 'test', 'rate': 48000, 'output': 'o', 'program_active': False, 'master_db': 0.0, 'master_mute': False,
                    'channels': [], 'mics': [], 'dj_group': {'gain_db': gain['v'], 'mute': False}, 'aux_routes': {}, 'capture_active': False,
                    'mixer_buses': {'buses': [], 'dj_sends': []}, 'duck': {'on': False, 'mic': 'mic-1'}}
        if op == 'command':
            assert req['origin'] == 'agent', req
            commands.append(req['command'])
            gain['v'] = req['command'].get('db', gain['v'])
            return 'ok'
        return {'dj': {'set': {'on': False}, 'decks': []}, 'mics': {'mics': []}, 'ping': 'pong',
                'eq_apps': {'assigned': {}, 'labels': {}, 'hidden': []}}[op]

    def serve(s):
        with s:
            for line in s.makefile():
                s.sendall((json.dumps({'ok': answer(json.loads(line))}) + '\n').encode())

    def accept():
        while True:
            threading.Thread(target=serve, args=(listener.accept()[0],), daemon=True).start()
    threading.Thread(target=accept, daemon=True).start()


with tempfile.TemporaryDirectory(prefix='patch-mcp-remote-') as tmp:
    root = Path(tmp)
    run = root / 'run/omarchy-patch'
    run.mkdir(parents=True)
    (root / 'run').chmod(0o700)
    run.chmod(0o700)
    told = root / 'told'
    stub = root / 'notify-send'
    stub.write_text(f'#!/bin/sh\nfor last; do :; done\necho "$last" >> {told}\n')
    stub.chmod(0o755)
    subprocess.run(['mount', '--bind', str(stub), '/usr/bin/notify-send'], check=True)
    env = dict(os.environ, HOME=tmp, XDG_RUNTIME_DIR=str(root / 'run'), XDG_CONFIG_HOME=str(root / 'config'), XDG_STATE_HOME=str(root / 'state'),
               XDG_CACHE_HOME=str(root / 'cache'), XDG_DATA_HOME=str(root / 'data'), PIPEWIRE_REMOTE='none', PULSE_SERVER='unix:/nonexistent')
    engine(run / 'engine.sock')
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        port = s.getsockname()[1]
    cli = lambda *a: subprocess.run([str(binary), 'mcp', 'remote', *a], env=env, capture_output=True, text=True, timeout=10)
    assert cli('http://patch.example.com').returncode != 0, 'https only'
    server = subprocess.Popen([str(binary), 'mcp', 'remote', BASE, '--port', str(port)], env=env, stdout=subprocess.PIPE, text=True)
    server.stdout.readline()

    def http_(method, path, body=None, host=HOST, **headers):
        c = http.client.HTTPConnection('127.0.0.1', port, timeout=10)
        c.request(method, path, body, {'Host': host, **{k.replace('_', '-'): v for k, v in headers.items()}})
        r = c.getresponse()
        return r.status, dict((k.lower(), v) for k, v in r.getheaders()), r.read().decode()

    def form(path, fields, **headers):
        return http_('POST', path, urlencode(fields), Content_Type='application/x-www-form-urlencoded', **headers)

    try:
        # Nothing without a login, and the way to one.
        code, head, _ = http_('POST', '/mcp', '{}')
        assert code == 401
        meta = urlparse(re.search('resource_metadata="([^"]+)"', head['www-authenticate'])[1])
        assert meta.netloc == HOST
        resource = json.loads(http_('GET', meta.path)[2])
        assert resource['resource'] == BASE + '/mcp' and resource['authorization_servers'] == [BASE]
        auth = json.loads(http_('GET', '/.well-known/oauth-authorization-server')[2])
        assert auth['issuer'] == BASE and auth['code_challenge_methods_supported'] == ['S256']
        assert http_('GET', '/mcp', host='127.0.0.1')[0] == 421, 'not for a page that rebinds its name'
        assert http_('GET', '/')[0] == 404

        # Registration: Claude, and nobody else.
        register = lambda uri: http_('POST', urlparse(auth['registration_endpoint']).path, json.dumps({'redirect_uris': [uri]}), Content_Type='application/json')
        code, _, body = register(CALLBACK)
        assert code == 201
        client = json.loads(body)['client_id']
        assert register('https://evil.example/cb')[0] == 400

        verifier = 'v' * 50
        challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b'=').decode()
        ask = {'response_type': 'code', 'client_id': client, 'redirect_uri': CALLBACK, 'code_challenge': challenge,
               'code_challenge_method': 'S256', 'state': 's&"<x>', 'resource': BASE + '/mcp', 'scope': 'patch offline_access'}
        code, head, page = http_('GET', '/authorize?' + urlencode(ask))
        assert code == 200 and 'omarchy-patch mcp remote code' in page and '<x>' not in page
        for bad in ({'redirect_uri': 'https://evil.example/cb'}, {'code_challenge_method': 'plain'}, {'resource': 'https://other.example/mcp'}):
            code, head, _ = http_('GET', '/authorize?' + urlencode(ask | bad))
            assert code == 400 and 'location' not in head, bad

        # The code this computer shows: without one there is no way in.
        login = lambda typed, origin=BASE: form('/authorize', ask | {'code': typed}, Origin=origin)
        assert login('')[0] == login('AAAAA-AAAAA')[0] == 403
        shown = cli('code').stdout.split()[0]
        assert re.fullmatch('[2-9A-HJ-KM-NP-Z]{5}-[2-9A-HJ-KM-NP-Z]{5}', shown), shown
        assert login(shown, 'https://evil.example')[0] == 403
        assert login('WRONG-WRONG')[0] == 403
        code, head, _ = login(shown.lower())
        assert code == 303 and head['location'].startswith(CALLBACK + '?'), head
        back = parse_qs(urlparse(head['location']).query)
        assert back['state'] == [ask['state']]
        assert login(shown)[0] == 403, 'a code works once'

        # Tokens: only with the verifier, and once.
        trade = {'grant_type': 'authorization_code', 'client_id': client, 'code': back['code'][0], 'redirect_uri': CALLBACK,
                 'code_verifier': verifier, 'resource': BASE + '/mcp'}
        assert form('/token', trade | {'code_verifier': 'x' * 50})[0] == 400
        assert form('/token', trade)[0] == 400, 'a wrong verifier spends it'
        code, head, _ = login(cli('code').stdout.split()[0])
        trade['code'] = parse_qs(urlparse(head['location']).query)['code'][0]
        code, _, body = form('/token', trade)
        tokens = json.loads(body)
        assert code == 200 and tokens['token_type'] == 'Bearer'
        assert 'now control Patch' in told.read_text(), 'the user is told'
        assert form('/token', trade)[0] == 400

        def rpc(m, token=None, **headers):
            code, _, body = http_('POST', '/mcp', m if isinstance(m, str) else json.dumps(m), Content_Type='application/json',
                                  Accept='application/json, text/event-stream', Authorization='Bearer ' + (token or tokens['access_token']), **headers)
            return code, json.loads(body) if body.startswith('{') else None

        def call(tool, **args):
            code, r = rpc({'jsonrpc': '2.0', 'id': 7, 'method': 'tools/call', 'params': {'name': tool, 'arguments': args}}, MCP_Protocol_Version='2025-06-18')
            assert code == 200 and r['id'] == 7
            return r

        code, r = rpc({'jsonrpc': '2.0', 'id': 1, 'method': 'initialize', 'params': {'protocolVersion': '2025-06-18', 'clientInfo': {'name': 'claude'}}})
        assert code == 200 and r['result']['protocolVersion'] == '2025-06-18'
        assert rpc({'jsonrpc': '2.0', 'method': 'notifications/initialized'}) == (202, None)
        tools = {t['name'] for t in rpc({'jsonrpc': '2.0', 'id': 2, 'method': 'tools/list'})[1]['result']['tools']}
        assert 'get_state' in tools and not {'set_microphone', 'set_ducking'} & tools, tools
        assert call('get_state')['result']['isError'] is False
        denied = call('set_level', strip='master', level_db=-26, muted=True)['result']
        assert denied['isError'] and 'fixed at 0 dB' in denied['structuredContent']['error'] and not commands
        assert call('set_level', strip='dj', level_db=-6)['result']['structuredContent']['mixer']['dj']['level_db'] == -6
        assert [c['op'] for c in commands] == ['mixer.set_gain']
        # No microphone from afar, whatever is asked.
        assert call('set_microphone', mic='mic-1', in_the_mix=True)['error']['code'] == -32602
        assert call('set_ducking', on=True)['error']['code'] == -32602
        assert len(commands) == 1

        # What is wrong is answered, and survived.
        assert rpc('{nope')[0] == 400
        assert rpc({'jsonrpc': '2.0', 'id': 1, 'method': 'ping'}, MCP_Protocol_Version='1999-01-01')[0] == 400
        assert rpc({'jsonrpc': '2.0', 'id': 1, 'method': 'ping'}, Origin='https://evil.example')[0] == 403
        assert rpc([])[1]['error']['code'] == -32600
        assert http_('GET', '/mcp', Authorization='Bearer ' + tokens['access_token'])[0] == 405
        assert rpc({}, token='0' * 64)[0] == 401
        assert http_('POST', '/token', b'', Content_Length=str(300 << 10))[0] == 413
        quiet = [socket.create_connection(('127.0.0.1', port)) for _ in range(20)]
        assert call('get_state')['result']['isError'] is False, 'silent connections are in nobody\'s way'
        for s in quiet:
            s.close()

        # New tokens; then a restart, which logs nobody out; then forget, which does.
        code, _, body = form('/token', {'grant_type': 'refresh_token', 'client_id': client, 'refresh_token': tokens['refresh_token']})
        assert code == 200
        tokens = json.loads(body)
        server.kill()
        server.wait()
        server = subprocess.Popen([str(binary), 'mcp', 'remote', BASE, '--port', str(port)], env=env, stdout=subprocess.PIPE, text=True)
        server.stdout.readline()
        assert call('get_state')['result']['isError'] is False
        assert cli('forget').returncode == 0
        assert rpc({'jsonrpc': '2.0', 'id': 1, 'method': 'ping'})[0] == 401
        code, _, body = form('/token', {'grant_type': 'refresh_token', 'client_id': client, 'refresh_token': tokens['refresh_token']})
        assert code == 400 and json.loads(body)['error'] == 'invalid_grant'
        # Idle, it does nothing at all.
        ticks = lambda: sum(map(int, Path(f'/proc/{server.pid}/stat').read_text().rsplit(')')[1].split()[11:13]))
        before = ticks()
        time.sleep(2)
        assert ticks() == before
        # An update of Patch: it makes way for the new program after an answer.
        copy = root / 'omarchy-patch'
        shutil.copy(binary, copy)
        server.kill()
        server.wait()
        server = subprocess.Popen([str(copy), 'mcp', 'remote', BASE, '--port', str(port)], env=env, stdout=subprocess.PIPE, text=True)
        server.stdout.readline()
        assert http_('GET', '/')[0] == 404 and server.poll() is None
        shutil.copy(binary, root / 'new')
        (root / 'new').rename(copy)
        assert http_('GET', '/')[0] == 404
        assert server.wait(timeout=5) == 0
        # On and off: a service that runs this program with this address.
        (root / 'bin').mkdir()
        (root / 'bin/systemctl').write_text(f'#!/bin/sh\necho "$*" >> {root}/systemctl\n')
        (root / 'bin/systemctl').chmod(0o755)
        env['PATH'] = f"{root}/bin:{env['PATH']}"
        r = cli('on', BASE + '/')
        assert r.returncode == 0 and BASE + '/mcp' in r.stdout, r
        unit = (root / 'config/systemd/user/patch-mcp-remote.service').read_text()
        assert f'ExecStart="{binary}" mcp remote {BASE}\n' in unit, unit
        assert cli('on', 'https://x.example.com:8443').returncode != 0
        assert cli('off').returncode == 0
        assert (root / 'systemctl').read_text().splitlines()[-1] == '--user disable --now patch-mcp-remote.service'
        private = [p for p in (root / 'config/omarchy-patch/mcp-remote').rglob('*') if p.stat().st_mode & 0o077]
        assert not private, private
        print('PASS: only Claude, only with the code, no microphone; tokens turn over, last a restart and are forgotten')
    finally:
        server.kill()
        subprocess.run(['umount', '/usr/bin/notify-send'])
