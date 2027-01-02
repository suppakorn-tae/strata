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

def catalog(issues):
    """Keep live fallback IDs out of the generated plan and Project cache."""
    return {**tasks, **{k: row['extra'] for k, row in issues.items() if 'extra' in row}}


def github(project=False):
    issues = {}
    for name in ('strata','nephos-platform'):
        for row in api(f'repos/suppakorn-tae/{name}/issues?state=all&per_page=100'):
            if 'pull_request' in row: continue
            found = re.search(r'<!-- nx-mvp1:([\w-]+) -->',row['body'] or '')
            if not found:
                key = f"GH-{name}-{row['number']}"
                gate = (row['body'] or '').startswith('<!-- nx-mvp1-gate:') or any(
                    label['name'].lower() == 'mvp1-coordination' for label in row['labels'])
                row['extra'] = dict(repo=name, deps=[], locks=[key], gate=gate)
                issues[key] = row
                continue
            k = found[1]
            if k not in tasks or tasks[k]['repo']!=name:
                raise SystemExit('Unknown task. Pull the latest plan before continuing.')
            if k in issues: raise SystemExit('Duplicate issue marker '+k)
            issues[k] = row
    if project:
        for name in ('strata', 'nephos-platform'):
            rows = [row for key, row in issues.items()
                    if row.get('extra', tasks.get(key))['repo'] == name]
            extra = [r for r in rows if 'extra' in r]
            print(f"{name}: {len(rows)} issues, {len(rows)-len(extra)} planned, "
                  f"{len(extra)} additional, {sum(r['extra']['gate'] for r in extra)} automated")
        return {key: row for key, row in issues.items() if key in tasks}
    return issues


def held(row):
    extra = row.get('extra', {})
    return (row.get('state_reason') == 'not_planned' or extra.get('gate') or
            (extra and (row.get('issue_dependencies_summary') or {}).get('blocked_by', 0)) or
            any(label['name'].lower() == 'blocked' for label in row['labels']))

def choose(issues, count, offline=False, all_repos=False):
    done=set()
    busy=set()
    ready=[]
    entries = catalog(issues)
    for k,c in entries.items():
        issue=issues.get(k)
        if issue and issue['state']=='open' and (issue['assignees'] or issue.get('review')):
            busy.update(c['locks'])
        if not offline and not issue: continue
        if not set(c['deps'])<=done: continue
        if issue:
            if held(issue): continue
            if issue['state']=='closed':
                done.add(k)
                continue
            if issue['assignees'] or issue.get('review'): continue
        ready.append(k)
    selection=[]
    for k in ready:
        c=entries[k]
        if (not all_repos and c['repo']!=repo) or busy.intersection(c['locks']): continue
        selection.append(k)
        busy.update(c['locks'])
        if len(selection)==count: break
    return selection

def show(k, issues):
    c=catalog(issues)[k]
    if c['repo']!=repo: raise SystemExit('Open this task in '+c['repo'])
    if 'extra' in issues.get(k, {}):
        row = issues[k]
        print(row['title'], row['html_url'], row['body'] or '', sep='\n')
        return
    markdown=(BRIEFS/c['file']).read_text()
    print(markdown.split('## '+k+'\n',1)[1].split('\n## ',1)[0].strip())

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--offline',action='store_true',help='Preview initial tasks only')
    parser.add_argument('--show',choices=None,metavar='ID')
    parser.add_argument('--count',type=int,default=1)
    parser.add_argument('--summary',action='store_true',help='Print IDs and issue links without full briefs')
    parser.add_argument('--all-repos',action='store_true',help='Summarize ready tasks across both repositories')
    parser.add_argument('--inventory',action='store_true',help='List every issue and its current state')
    args=parser.parse_args()
    if args.inventory and (args.offline or args.show):
        parser.error('Use --inventory online without --show')
    if args.show and (args.summary or args.all_repos):
        parser.error('Use --show in the owning checkout without queue options')
    if args.show:
        issues = {} if args.offline or args.show in tasks else github()
        if args.show not in catalog(issues): parser.error('unknown task ID')
        show(args.show, issues)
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
        entries = catalog(issues)
        if args.inventory:
            from activity import states
            for key, (availability, status) in states(issues).items():
                row = issues[key]
                if args.all_repos or entries[key]['repo'] == repo:
                    print(key, row['state'], availability, status, row['html_url'], row['title'])
            parser.exit()
        chosen=choose(issues,args.count,args.offline,args.all_repos)
        if not chosen: print('No unassigned ready issue here. Check existing claims, dependencies and publication status.')
        for k in chosen:
            issue=issues.get(k,{})
            if args.summary or args.all_repos:
                print(entries[k]['repo'], k, issue.get('title','').removeprefix(f'[{k}] '), issue.get('html_url',''))
            else:
                print(k,issue.get('html_url',''))
                show(k, issues)
