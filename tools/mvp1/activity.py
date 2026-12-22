"""Claim or release an MVP 1 issue and reconcile the shared GitHub Project."""
import argparse
from collections import defaultdict
import json
import re
import subprocess
import time

import next as picker

OWNER = 'suppakorn-tae'
TITLE = 'Nephos × Strata · MVP 1'
STATUS = {'Todo': 'GRAY', 'In Progress': 'YELLOW', 'In Review': 'PURPLE', 'Done': 'GREEN'}
FIELDS = 'id name options { id name color description }'


def gh(*args):
    return json.loads(subprocess.check_output(['gh', *map(str, args)], text=True) or 'null')


def graphql(query, **variables):
    payload = json.dumps(dict(query=query, variables=variables))
    result = json.loads(subprocess.check_output(
        ['gh', 'api', 'graphql', '--input', '-'], input=payload, text=True))
    if result.get('errors'):
        raise SystemExit('Incomplete GitHub response. Retry the sync.')
    return result['data']


def activity(issues):
    """Use linked PRs from trusted branches and expire assignments predating a reopen."""
    reviews = set()
    query = """query($repo: String!, $endCursor: String) {
      repository(owner:"suppakorn-tae", name:$repo) {
        pullRequests(first:50, after:$endCursor, states:OPEN, baseRefName:"main") {
          pageInfo { hasNextPage endCursor }
          nodes { isCrossRepository closingIssuesReferences(first:100) {
            nodes { url } pageInfo { hasNextPage }
          } }
        }
      }
    }"""
    for repo in ('strata', 'nephos-platform'):
        pages = gh('api', 'graphql', '--paginate', '--slurp', '-f', 'query='+query, '-f', 'repo='+repo)
        for page in pages:
            for pr in page['data']['repository']['pullRequests']['nodes']:
                if pr['isCrossRepository']:
                    continue
                links = pr['closingIssuesReferences']
                if links['pageInfo']['hasNextPage']:
                    raise SystemExit('Too many closing references on a PR. Check issue links.')
                reviews.update(row['url'] for row in links['nodes'])
    assigned = {row['node_id']: row for row in issues.values()
                if row['state'] == 'open' and row['assignees']}
    for start in range(0, len(assigned), 50):
        ids = list(assigned)[start:start+50]
        nodes = graphql("""query($ids:[ID!]!) { nodes(ids:$ids) { ... on Issue {
          id timelineItems(last:1, itemTypes:[ASSIGNED_EVENT, REOPENED_EVENT]) {
            nodes { __typename }
          }
        } } }""", ids=ids)['nodes']
        if {n['id'] for n in nodes if n} != set(ids):
            raise SystemExit('Could not verify assignment history.')
        for node in nodes:
            events = node['timelineItems']['nodes']
            if events and events[-1]['__typename'] == 'ReopenedEvent':
                row = assigned[node['id']]
                row['previous_assignees'] = row['assignees']
                row['assignees'] = []
    for row in issues.values():
        row['review'] = row['state'] == 'open' and row['html_url'] in reviews


def states(issues):
    busy = defaultdict(set)
    result = {}
    for key, row in issues.items():
        if row['state'] == 'open' and (row['assignees'] or row.get('review')):
            for lock in picker.tasks[key]['locks']:
                busy[lock].add(key)
    for key, task in picker.tasks.items():
        if key not in issues:
            continue
        row = issues[key]
        closed = row['state'] == 'closed'
        held = row.get('state_reason') == 'not_planned' or any(
            label['name'].lower() == 'blocked' for label in row['labels'])
        blocked = held or any(result.get(dep, (None,))[0] != 'Done' for dep in task['deps'])
        conflict = any(busy[lock] - {key} for lock in task['locks'])
        active = bool(row['assignees'] or row.get('review'))
        if blocked or (not closed and conflict):
            available = 'Blocked'
        elif closed:
            available = 'Done'
        else:
            available = 'Claimed' if active else 'Ready'
        if closed:
            status = 'Todo' if held else 'Done'
        elif row.get('review'):
            status = 'In Review'
        else:
            status = 'In Progress' if active else 'Todo'
        result[key] = available, status
    return result


def options(field):
    return {o['name'].casefold(): o['id'] for o in field['options']}


def prepare(field):
    """Only setup may extend Status. Preserve every existing option and its ID."""
    missing = [name for name in STATUS if name.casefold() not in options(field)]
    if not missing:
        return field
    items = [dict(o, description=o['description'] or '') for o in field['options']]
    for name in missing:
        items.append(dict(name=name, color=STATUS[name], description='MVP 1 task status'))
    updated = graphql("""mutation($input:UpdateProjectV2FieldInput!) {
      updateProjectV2Field(input:$input) { projectV2Field {
        ... on ProjectV2SingleSelectField { """ + FIELDS + """ }
      } }
    }""", input=dict(fieldId=field['id'], singleSelectOptions=items))
    result = updated['updateProjectV2Field']['projectV2Field']
    if not options(field).items() <= options(result).items():
        raise SystemExit('Unexpected Status option changes. Inspect the Project.')
    return result


def board(setup=False):
    # The owner is a user. Avoid gh project list probing organization access.
    query = """query($login: String!, $endCursor: String) {
      user(login:$login) {
        projectsV2(first:100, after:$endCursor) {
          nodes { id title closed viewerCanUpdate }
          pageInfo { hasNextPage endCursor }
        }
      }
    }"""
    pages = gh('api', 'graphql', '--paginate', '--slurp',
               '-f', 'query='+query, '-f', 'login='+OWNER)
    found = [p for page in pages for p in page['data']['user']['projectsV2']['nodes']
             if p and p['title'] == TITLE and not p['closed']]
    if len(found) != 1:
        raise SystemExit('Expected one MVP 1 Project. Check gh authentication and project scope.')
    project = found[0]
    if not project['viewerCanUpdate']:
        raise SystemExit('Token cannot update the MVP 1 Project.')
    fields = graphql("""query($id:ID!) { node(id:$id) { ... on ProjectV2 {
      fields(first:100) { nodes { ... on ProjectV2SingleSelectField { """ + FIELDS + """ } } }
    } } }""", id=project['id'])['node']['fields']['nodes']
    fields = {f['name']: f for f in fields if f.get('name') in ('Availability', 'Status')}
    if set(fields) != {'Availability', 'Status'}:
        raise SystemExit('Missing Availability or Status field.')
    if setup:
        fields['Status'] = prepare(fields['Status'])
    for name, required in [('Status', STATUS), ('Availability', ('Ready', 'Blocked', 'Claimed', 'Done'))]:
        if any(value.casefold() not in options(fields[name]) for value in required):
            raise SystemExit('Check '+name+' options. Run activity.py setup as the Project owner.')
    return project, fields


def apply_updates(project_id, edits):
    # Batch mutations and retry by reading the board again on the next run.
    for start in range(0, len(edits), 20):
        batch = edits[start:start+20]
        variables = {}
        declarations, mutations = [], []
        for i, (item, field, value) in enumerate(batch):
            key = f'v{i}'
            variables[key] = dict(projectId=project_id, itemId=item, fieldId=field,
                                  value=dict(singleSelectOptionId=value))
            declarations.append(f'${key}:UpdateProjectV2ItemFieldValueInput!')
            mutations.append(f'{key}:updateProjectV2ItemFieldValue(input:${key})' +
                             '{projectV2Item{id}}')
        data = graphql('mutation('+','.join(declarations)+'){'+' '.join(mutations)+'}', **variables)
        for i, (item, _, _) in enumerate(batch):
            if data[f'v{i}']['projectV2Item']['id'] != item:
                raise SystemExit('Unexpected Project update response.')
        print(f'Updated {start+len(batch)}/{len(edits)} fields', flush=True)
        if start+len(batch) < len(edits):
            time.sleep(1)


def items(project_id):
    # Avoid downloading all issue bodies a second time via gh project item-list.
    query = """query($id: ID!, $endCursor: String) {
      node(id:$id) { ... on ProjectV2 { items(first:100, after:$endCursor) {
        pageInfo { hasNextPage endCursor }
        nodes {
          id content { ... on Issue { url } }
          availability: fieldValueByName(name:"Availability") {
            ... on ProjectV2ItemFieldSingleSelectValue { optionId }
          }
          status: fieldValueByName(name:"Status") {
            ... on ProjectV2ItemFieldSingleSelectValue { optionId }
          }
        }
      } } }
    }"""
    pages = gh('api', 'graphql', '--paginate', '--slurp', '-f', 'query='+query, '-f', 'id='+project_id)
    return {row['content']['url']: row for page in pages
            for row in page['data']['node']['items']['nodes'] if (row.get('content') or {}).get('url')}


def attach_missing(project_id, issues, by_url):
    """Restore published cards, including a concurrent import of the same issue."""
    missing = [key for key, row in issues.items() if row['html_url'] not in by_url]
    if not missing:
        return by_url
    for key in missing:
        issue = issues[key]
        if (issue['user']['login'] != OWNER or not issue['title'].startswith(f'[{key}] ')
                or not (issue['body'] or '').startswith(f'<!-- nx-mvp1:{key} -->')):
            raise SystemExit(f'Check publisher, title and marker for {key} before attaching.')
    for key in missing:
        issue = issues[key]
        result = graphql("""mutation($input:AddProjectV2ItemByIdInput!) {
          addProjectV2ItemById(input:$input) { item { id content { ... on Issue { url } } } }
        }""", input=dict(projectId=project_id, contentId=issue['node_id']))
        item = result['addProjectV2ItemById']['item']
        if item['content']['url'] != issue['html_url']:
            raise SystemExit('Unexpected Project item for '+key)
        print('Attached', key, issue['html_url'], flush=True)
    return items(project_id)


def sync(issues, project, fields, focus=None):
    by_url = attach_missing(project['id'], issues, items(project['id']))
    values = states(issues)
    edits = []
    for key in sorted(values, key=lambda k: k != focus):
        item = by_url.get(issues[key]['html_url'])
        if not item:
            raise SystemExit('Missing Project item for '+key+'. Check Project access.')
        for name, value in zip(('Availability', 'Status'), values[key]):
            field = fields[name]
            choice = options(field)[value.casefold()]
            if (item.get(name.lower()) or {}).get('optionId') != choice:
                edits.append((item['id'], field['id'], choice))
    apply_updates(project['id'], edits)
    print(f'Checked {len(values)} tasks, {len(edits)} field changes.')
    if focus:
        print(focus, *values[focus])


def load():
    issues = picker.github()
    if issues.keys() != picker.tasks.keys():
        raise SystemExit('Incomplete issue list. Verify access to both repositories.')
    activity(issues)
    return issues


def change(args, issues):
    key = args.task
    row = issues[key]
    if row['state'] != 'open' or row.get('review'):
        raise SystemExit('Task is closed or has a linked PR.')
    login = gh('api', 'user')['login']
    path = f"repos/{OWNER}/{picker.tasks[key]['repo']}/issues/{row['number']}"
    names = [a['login'] for a in row['assignees']]
    previous = [a['login'] for a in row.get('previous_assignees', [])]
    claim = args.command == 'claim'
    if claim and states(issues)[key][0] != 'Ready':
        raise SystemExit('Task is already claimed or blocked.')
    if previous and previous != [login]:
        raise SystemExit('Review the previous assignment before reclaiming.')
    if not claim and names != [login]:
        raise SystemExit('Only the sole current assignee can release a task.')
    fresh = gh('api', path)
    if (fresh['updated_at'] != row['updated_at'] or fresh['state'] != 'open' or
            fresh['assignees'] != (row.get('previous_assignees') or row['assignees'])):
        raise SystemExit('Issue changed. Recheck before proceeding.')
    marker = '<!-- nx-agent '+args.agent+' '+args.branch+' -->'
    if not claim:
        pages = gh('api', '--paginate', '--slurp', path+'/comments?per_page=100')
        claims = [c['body'] for page in pages for c in page if c['user']['login'] == login
                  and (c['body'] or '').startswith('<!-- nx-agent ')]
        if not claims or not claims[-1].startswith(marker+'\n**Claimed '+key+'**'):
            raise SystemExit('Claim belongs to another agent or branch. Check the latest handoff.')
    if previous or not claim:
        gh('api', path+'/assignees', '-X', 'DELETE', '-f', 'assignees[]='+login)
    if claim:
        gh('api', path+'/assignees', '-f', 'assignees[]='+login)
    actual = gh('api', path)
    if actual['state'] != 'open' or [a['login'] for a in actual['assignees']] != ([login] if claim else []):
        raise SystemExit('Assignment changed. Inspect the issue before starting work.')
    action = 'Claimed' if claim else 'Released'
    body = f"{marker}\n**{action} {key}** by `{args.agent}` on `{args.branch}`."
    if claim:
        body += f"\n\nModel: `{args.model}` · Effort: `{args.effort}`"
    try:
        gh('api', path+'/comments', '-f', 'body='+body)
    except subprocess.CalledProcessError:
        print('Assignment changed but comment failed. Check the issue and restore the handoff before continuing.')
        raise
    print(action, key, actual['html_url'], flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    commands.add_parser('setup')
    commands.add_parser('sync')
    for action in ('claim', 'release'):
        sub = commands.add_parser(action)
        sub.add_argument('task')
        sub.add_argument('--agent', required=True)
        sub.add_argument('--branch', required=True)
        if action == 'claim':
            sub.add_argument('--model', required=True)
            sub.add_argument('--effort', required=True)
    args = parser.parse_args()
    task = getattr(args, 'task', None)
    if task:
        if task not in picker.tasks or not args.branch.startswith('mvp1/'+task+'-'):
            parser.error('Use a known task ID and mvp1/ID-topic branch.')
        for value in vars(args).values():
            if not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9_./ +()-]{0,119}', value) or '-->' in value:
                parser.error('Use a short plain-text name, model, effort and branch.')
        subprocess.run(['git', 'check-ref-format', '--branch', args.branch], check=True, stdout=subprocess.DEVNULL)
    project, fields = board(args.command == 'setup')
    issues = load()
    if task:
        change(args, issues)
        issues = load()
    sync(issues, project, fields, task)
    if args.command == 'claim' and states(issues)[task] != ('Claimed', 'In Progress'):
        raise SystemExit('Conflict after assignment. Resolve before dispatching work.')


if __name__ == '__main__':
    main()
