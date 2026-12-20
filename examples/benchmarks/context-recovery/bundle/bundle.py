import argparse
import zipfile

parser = argparse.ArgumentParser(description='Build a ZIP from named members')
parser.add_argument('--archive', required=True)
parser.add_argument('--member', action='append', required=True, metavar='FILE')
args = parser.parse_args()
with zipfile.ZipFile(args.archive, 'w') as bundle:
    for name in args.member:
        bundle.write(name)
