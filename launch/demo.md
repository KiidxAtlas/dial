# Fixing a discount calculation with a local model

[Watch the silent CLI clip](dial-demo.mp4) · [Final frame](dial-demo.png)

**0:00 — Reproduce.** The Python function returns the amount saved, not the amount due. At 25% off $80 it returns $20 instead of $60. The check exits 1.

**0:05 — Ask Dial.** Dial sends the function to Inkling 2 Mini running on the same Mac in LM Studio. Tools are disabled. The model tries to use search and read anyway; Dial rejects those requests. The extra `searchreadreadreadread` line in stdout is real. The proposed code multiplies the price by the remaining fraction.

**0:14 — Review and verify.** After reviewing the response, we keep just its two Python lines and rerun the check. The 25%, 0% and 100% cases all pass (exit 0). Dial did not edit the file or run the checks.

## Capture notes

Scripted shell commands and actual PTY output, rendered with Pillow and FFmpeg at 1600×900, 12 fps. The prompts, captions, timing and line wrapping are editorial. The clip combines takes, omits stderr diagnostics and condenses a 27-second inference call. The failure was recaptured with a shorter error message. This is not a speed benchmark or an unedited first attempt. The setup used an isolated temporary home and synthetic project, not a personal desktop or an existing session. Dial reported `0.4.14` (`a72fbc7faeef`, dirty build). No hosted model was used.

## Try it in a disposable directory

Use a local OpenAI-compatible server with a model you already have loaded. Adjust the endpoint and model name as needed. Save this as `price.py`:

```python
def discount(price, percent):
    return price * percent / 100
```

Save this as `check.py`:

```python
from price import discount
for p, pct, expected in [(80,25,60),(50,0,50),(30,100,0)]:
    got = discount(p,pct)
    print(f'{pct}% off ${p}: expected ${expected}, got ${got:g}')
    if got != expected: raise SystemExit('Check failed')
print('3 checks passed')
```

Run `python3 check.py` to see the failure. Then request a suggestion:

```sh
echo 'Only output 2 lines of Python code to replace the function. No commentary or markdown.' > role
dial --endpoint http://127.0.0.1:1234/v1 \
    -m thinkingmachines/inkling-2-mini --no-tools \
    --system-prompt role -q \
    -p "Fix to return final price: $(cat price.py)" \
    > candidate.py
cat candidate.py
```

Responses vary. Review the entire result and copy only the correct function into `price.py` before rerunning `python3 check.py`. The clip's `tail -2` was specific to that reviewed response; don't automatically execute generated code. The cases use whole dollars and do not test currency rounding.
