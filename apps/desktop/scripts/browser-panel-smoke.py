"""Drive the real Desktop Browser panel through stdio MCP against a local fixture."""

import base64
import functools
import http.server
import json
import os
import re
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import threading
import time


def smoke(exe, root):
    project = root / 'project \u65e5\u672c\u8a9e'
    unrelated = root / 'other project'
    project.mkdir()
    unrelated.mkdir()
    (project / 'index.html').write_text('''<!doctype html><title>Panel fixture</title>
        <form onsubmit="event.preventDefault(); window.submitted = true">
        <input id="entry" onkeydown="if(event.key==='x') event.preventDefault()">
        <select id="choice"><option>First</option><option disabled>Skip</option><option>Last</option></select>
        <button>Smoke button</button></form>''')
    (project / 'second.html').write_text('<!doctype html><title>Second fixture</title><h1>Second page</h1>')
    env = {**os.environ, 'HOME': str(root / 'home'), 'USERPROFILE': str(root / 'home'),
           'XDG_CONFIG_HOME': str(root / 'config'), 'XDG_DATA_HOME': str(root / 'data'),
           'XDG_CACHE_HOME': str(root / 'cache'), 'DIAL_HOME': str(root / 'dial'),
           'APPDATA': str(root / 'roaming'), 'LOCALAPPDATA': str(root / 'local'),
           'WEBVIEW2_USER_DATA_FOLDER': str(root / 'webview')}
    Path(env['HOME']).mkdir()

    def rpc(method, *, cwd=project, **params):
        request = {'jsonrpc': '2.0', 'id': 1, 'method': method, 'params': params}
        reply = subprocess.run([exe, '--browser-mcp'], cwd=cwd, env=env, encoding='utf-8',
                               input=json.dumps(request) + '\n', stdout=subprocess.PIPE,
                               timeout=45, check=True)
        envelope = json.loads(reply.stdout)
        assert envelope['id'] == request['id'], envelope
        return envelope['result']

    def assert_unavailable(cwd):
        assert rpc('tools/list', cwd=cwd)['tools'] == []
        result = rpc('tools/call', cwd=cwd, name='browser_tab', arguments={'action': 'list'})
        assert result['isError'], result
        assert all(part['type'] == 'text' for part in result['content']), result

    assert rpc('initialize')['serverInfo']['name'] == 'dial-desktop'
    assert_unavailable(project)

    handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=str(project))
    with http.server.ThreadingHTTPServer(('127.0.0.1', 0), handler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        log_path = root / 'desktop.log'
        with log_path.open('wb') as log:
            app_env = {**env, 'RUST_BACKTRACE': '1'}
            app = subprocess.Popen([exe, '--preview=empty', project], cwd=project, env=app_env,
                                   stdout=log, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + 90
            while time.monotonic() < deadline:
                if app.poll() is not None:
                    log = log_path.read_text(encoding='utf-8', errors='replace')
                    raise RuntimeError(f'Desktop exited during startup: {app.returncode}\n{log[-8000:]}')
                if any(t['name'] == 'browser_open' for t in rpc('tools/list')['tools']):
                    # The bridge can be ready before the frontend's open-event listener.
                    page = rpc('tools/call', name='browser_open', arguments={
                        'url': f'http://127.0.0.1:{server.server_port}/'})
                    if not page['isError'] and 'Smoke button' in page['content'][0]['text']:
                        break
                time.sleep(0.5)
            else:
                log = log_path.read_text(encoding='utf-8', errors='replace')
                raise RuntimeError(f'Browser panel did not load the local fixture\n{log[-8000:]}')
            assert_unavailable(unrelated)
            def call(name, **args):
                result = rpc('tools/call', name=name, arguments=args)
                assert not result['isError'], result['content'][0]['text']
                return result['content'][0]['text']

            call('browser_click', selector='#entry')
            for key in ('a', 'b', 'ArrowLeft', '!', 'Delete', 'Backspace', 'x', 'Enter',
                        'Tab', 'ArrowDown', 'Shift+Tab'):
                call('browser_press', key=key)
            state = call('browser_eval', script='''return [document.querySelector('#entry').value,
                document.querySelector('#choice').value, document.activeElement.id, window.submitted]''')
            assert json.loads(state) == ['a', 'Last', 'entry', True], state
            def active_tab():
                return int(re.search(r'^\* tab (\d+):', call('browser_tab', action='list'), re.M)[1])

            first = active_tab()
            call('browser_tab', action='new')
            second = active_tab()
            assert second != first
            second_url = f'http://127.0.0.1:{server.server_port}/second.html'
            assert 'Second page' in call('browser_open', url=second_url)
            call('browser_tab', action='select', id=first)
            assert json.loads(call('browser_eval', script="return document.querySelector('#entry').value")) == 'a'
            call('browser_tab', action='close', id=second)
            assert active_tab() == first
            assert rpc('tools/call', name='browser_tab', arguments={'action': 'select', 'id': second})['isError']
            assert 'no native default' in call('browser_press', key='Escape')
            assert rpc('tools/call', name='browser_press', arguments={'key': 'Ctrl+L'})['isError']
            reply = rpc('tools/call', name='browser_screenshot', arguments={})
            if sys.platform == 'linux':
                assert reply['isError'], 'Linux unexpectedly reported a successful panel capture'
                assert all(part['type'] == 'text' for part in reply['content'])
                assert 'available on macOS and Windows' in reply['content'][0]['text'], reply
            else:
                assert not reply['isError'], reply['content'][0]['text']
                image, = [part for part in reply['content'] if part['type'] == 'image']
                assert image['mimeType'] == 'image/png'
                png = base64.b64decode(image['data'], validate=True)
                assert len(png) <= 5 * 1024 * 1024
                assert png[:16] == b'\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR'
                assert min(struct.unpack('>II', png[16:24])) > 1
                assert png.endswith(b'IEND\xaeB`\x82')
        finally:
            app.kill()
            app.wait(timeout=10)
            server.shutdown()
    assert_unavailable(project)
    print(f'Browser panel interaction, capture contract and workspace isolation passed on {sys.platform}')


if __name__ == '__main__':
    # WebView2 helper processes can outlive the killed app and briefly hold profile files.
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
        smoke(Path(sys.argv[1]).resolve(strict=True), Path(tmp))
