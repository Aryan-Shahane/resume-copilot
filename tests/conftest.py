import os
from pathlib import Path

# Tests always run against the committed sample data, never your private data.local/.
os.environ["COPILOT_DATA"] = str(Path(__file__).resolve().parent.parent / "data")
