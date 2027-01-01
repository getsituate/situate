"""Select the publication SSH endpoint independently of the public website."""

import os
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent / 'immutable'))
import website_content


if __name__ == '__main__':
    topology = os.environ.get('HOSTING_TOPOLOGY', '')
    if len(sys.argv) != 4 or sys.argv[1] != 'deploy' or topology not in ('', 'blue-green'):
        sys.exit('Expected a known hosting topology and deploy DIRECTORY MAIN_SHA.')
    if topology == 'blue-green':
        website_content.SSH_TARGET = 'situate-website@state.getsituate.com'
    try:
        website_content.deliver(Path(sys.argv[2]).resolve(strict=True), sys.argv[3])
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(str(error))
