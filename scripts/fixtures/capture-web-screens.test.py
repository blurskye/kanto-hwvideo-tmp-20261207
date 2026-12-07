import runpy
import subprocess

capture = runpy.run_path('scripts/capture-web-screens.py')
assert [s['name'] for s in capture['select_screens'](['p10-tool-subagents', 'p06-tools-sheet'])] == ['p10-tool-subagents', 'p06-tools-sheet']
assert capture['select_screens'](None) == capture['SCREENS']
listed = subprocess.run(['python3', 'scripts/capture-web-screens.py', '--list'], check=True, capture_output=True, text=True).stdout.splitlines()
assert listed == [s['name'] for s in capture['SCREENS']]
assert len(listed) == len(set(listed))
print('PASS: exact screen selection and listing without packaging or app startup.')
