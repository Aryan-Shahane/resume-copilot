"""Entry point for the packaged app (ResumeCopilot.exe): opens the desktop app."""
import sys

from copilot.cli import main

if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
