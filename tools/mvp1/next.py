"""Read-only task picker. Uses gh authentication, never stores a credential."""
import argparse
import json
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent
BRIEFS = ROOT.parents[1]/'docs/mvp1'
data = json.loads((ROOT/'index.json').read_text())
repo = data['repo']
tasks = data['tasks']

def api(path):
    raw = subprocess.check_output(['gh','api','--paginate','--slurp',path],text=True)
    return [row for page in json.loads(raw) for row in page]

def github():
    issues = {}
    for name in ('strata','nephos-platform'):
        for row in api(f'repos/suppakorn-tae/{name}/issues?state=all&per_page=100'):
            if 'pull_request' in row: continue
            found = re.search(r'<!-- nx-mvp1:([\w-]+) -->',row['body'] or '')
            if not found: continue
            k = found[1]
            if k not in tasks or tasks[k]['repo']!=name:
                raise SystemExit('Unknown task. Pull the latest plan before continuing.')
            if k in issues: raise SystemExit('Duplicate issue marker '+k)
            issues[k] = row
    return issues

def choose(issues, count, offline=False, all_repos=False):
    done=set()
    busy=set()
    ready=[]
    for k,c in tasks.items():
        issue=issues.get(k)
        if issue and issue['state']=='open' and (issue['assignees'] or issue.get('review')):
            busy.update(c['locks'])
        if not offline and not issue: continue
        if not set(c['deps'])<=done: continue
        if issue:
            if issue.get('state_reason')=='not_planned': continue
            if any(label['name'].lower()=='blocked' for label in issue['labels']): continue
            if issue['state']=='closed':
                done.add(k)
                continue
            if issue['assignees'] or issue.get('review'): continue
        ready.append(k)
    selection=[]
    for k in ready:
        c=tasks[k]
        if (not all_repos and c['repo']!=repo) or busy.intersection(c['locks']): continue
        selection.append(k)
        busy.update(c['locks'])
        if len(selection)==count: break
    return selection

def show(k):
    c=tasks[k]
    if c['repo']!=repo: raise SystemExit('Open this task in '+c['repo'])
    markdown=(BRIEFS/c['file']).read_text()
    print(markdown.split('## '+k+'\n',1)[1].split('\n## ',1)[0].strip())

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--offline',action='store_true',help='Preview initial tasks only')
    parser.add_argument('--show',choices=None,metavar='ID')
    parser.add_argument('--count',type=int,default=1)
    parser.add_argument('--summary',action='store_true',help='Print IDs and issue links without full briefs')
    parser.add_argument('--all-repos',action='store_true',help='Summarize ready tasks across both repositories')
    args=parser.parse_args()
    if args.show and (args.summary or args.all_repos):
        parser.error('Use --show in the owning checkout without queue options')
    if args.show:
        if args.show not in tasks: parser.error('unknown task ID')
        show(args.show)
    else:
        if args.count<1: parser.error('positive count required')
        try:
            issues={} if args.offline else github()
            if not args.offline:
                from activity import activity
                activity(issues)
        except (FileNotFoundError,subprocess.CalledProcessError):
            raise SystemExit('Cannot verify GitHub progress. Check gh auth and access to both repositories.')
        if args.offline: print('Preview only. GitHub assignments and completion are unknown.')
        chosen=choose(issues,args.count,args.offline,args.all_repos)
        if not chosen: print('No unassigned ready issue here. Check existing claims, dependencies and publication status.')
        for k in chosen:
            issue=issues.get(k,{})
            if args.summary or args.all_repos:
                print(tasks[k]['repo'], k, issue.get('title','').removeprefix(f'[{k}] '), issue.get('html_url',''))
            else:
                print(k,issue.get('html_url',''))
                show(k)
