from pathlib import Path

Path('manifest.ini').write_text('[release]\nbuild = 18\nregion = west\ntrack = canary\n')
