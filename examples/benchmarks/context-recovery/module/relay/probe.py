import sys

from .stations import DELAYS

if __name__ == '__main__':
    print(min(sys.argv[1:], key=DELAYS.get))
