"""Test the same shared Project automation in standalone checkouts."""
import unittest
from types import SimpleNamespace
from unittest.mock import patch

import activity as a


def issue(key='N01-01', **kw):
    return dict(dict(state='open', labels=[], assignees=[], number=1, updated_at='time',
                     html_url='https://example.org/'+key, node_id=key), **kw)


def field(name, names):
    return dict(name=name, id=name+'ID', options=[
        dict(name=value, id=value+'ID', description='test', color='BLUE') for value in names])


class ActivityTest(unittest.TestCase):
    def test_user_project_lookup(self):
        project = dict(id='P', title=a.TITLE, closed=False, viewerCanUpdate=True)
        fields = [field('Status', a.STATUS), field('Availability', ['Ready','Blocked','Done','Claimed'])]
        pages = [dict(data=dict(user=dict(projectsV2=dict(nodes=[row]))))
                 for row in (dict(project, closed=True), project)]
        with patch.object(a, 'gh', return_value=pages) as cli, patch.object(
                a, 'graphql', return_value=dict(node=dict(fields=dict(nodes=fields)))) as query:
            self.assertEqual(a.board()[0]['id'], 'P')
            self.assertEqual(cli.call_args.args[:4], ('api','graphql','--paginate','--slurp'))
            self.assertIn('user(login:$login)', cli.call_args.args[5])
            project['viewerCanUpdate'] = False
            with self.assertRaisesRegex(SystemExit, 'cannot update'):
                a.board()
            query.assert_called_once()

    def test_lifecycle(self):
        row = issue()
        rows = {'N01-01': row, 'N01-02': issue('N01-02')}
        self.assertEqual(a.states(rows)['N01-01'], ('Ready', 'Todo'))
        self.assertEqual(a.states(rows)['N01-02'], ('Blocked', 'Todo'))
        row['assignees'] = [{'login': 'agent'}]
        self.assertEqual(a.states(rows)['N01-01'], ('Claimed', 'In Progress'))
        row['review'] = True
        self.assertEqual(a.states(rows)['N01-01'], ('Claimed', 'In Review'))
        row['assignees'] = []
        self.assertEqual(a.picker.choose(rows, 1, all_repos=True), [])
        row.update(review=False, state='closed', state_reason='completed')
        self.assertEqual(a.states(rows)['N01-01'], ('Done', 'Done'))
        self.assertEqual(a.states(rows)['N01-02'], ('Ready', 'Todo'))
        row['state_reason'] = 'not_planned'
        self.assertEqual(a.states(rows)['N01-01'], ('Blocked', 'Todo'))
        row.update(state='open', state_reason='reopened', labels=[dict(name='blocked')])
        self.assertEqual(a.states(rows)['N01-01'], ('Blocked', 'Todo'))
        self.assertEqual(a.states(rows)['N01-02'], ('Blocked', 'Todo'))

    def test_cross_repo_review_and_reopen(self):
        row = issue(assignees=[{'login': 'worker'}])
        other = issue('S01-01')
        rows = {'N01-01': row, 'S01-01': other}
        def pr(fork, target):
            return dict(isCrossRepository=fork, closingIssuesReferences=dict(
                nodes=[dict(url=target['html_url'])], pageInfo=dict(hasNextPage=False)))
        def page(*prs):
            return [dict(data=dict(repository=dict(pullRequests=dict(nodes=prs))))]
        events = dict(nodes=[dict(id='N01-01', timelineItems=dict(nodes=[{'__typename':'ReopenedEvent'}]))])
        with patch.object(a, 'gh', side_effect=[page(pr(False, other), pr(True, row)), page()]), \
                patch.object(a, 'graphql', return_value=events):
            a.activity(rows)
        self.assertEqual(a.states(rows)['N01-01'], ('Ready', 'Todo'))
        self.assertEqual(a.states(rows)['S01-01'], ('Claimed', 'In Review'))
        self.assertEqual(a.picker.choose(rows, 2, all_repos=True), ['N01-01'])

    def test_preserve_status_ids(self):
        current = field('Status', ['Todo', 'In progress', 'Done', 'Deferred'])
        def update(query, input):
            items = input['singleSelectOptions']
            self.assertEqual(items[:-1], current['options'])
            self.assertEqual(items[-1]['name'], 'In Review')
            items[-1]['id'] = 'review'
            return dict(updateProjectV2Field=dict(projectV2Field=dict(options=items)))
        with patch.object(a, 'graphql', side_effect=update) as call:
            result = a.prepare(current)
            self.assertEqual(a.prepare(result), result)
            call.assert_called_once()

    def test_attach_missing_published_item_then_refresh(self):
        key = 'N01-01'
        row = issue(user=dict(login=a.OWNER), title=f'[{key}] Fixture',
                    body=f'<!-- nx-mvp1:{key} -->', node_id='issue-id')
        card = dict(id='card', content=dict(url=row['html_url']))
        result = dict(addProjectV2ItemById=dict(item=card))
        with patch.object(a, 'items', return_value={row['html_url']: card}) as refresh, \
                patch.object(a, 'graphql', return_value=result) as write:
            rows = a.attach_missing('project', {key: row}, {})
            self.assertEqual(rows[row['html_url']], card)
            self.assertEqual(write.call_args.kwargs['input'],
                             dict(projectId='project', contentId='issue-id'))
            self.assertIs(a.attach_missing('project', {key: row}, rows), rows)
            write.assert_called_once()
            refresh.assert_called_once_with('project')
            for bad in (dict(user=dict(login='other')), dict(title='Unplanned'), dict(body='')):
                with self.assertRaises(SystemExit):
                    a.attach_missing('project', {key: dict(row, **bad)}, {})
            write.assert_called_once()

    def test_only_changed_fields_and_tasks(self):
        fields = {'Availability': field('Availability', ['Ready', 'Claimed']),
                  'Status': field('Status', a.STATUS)}
        row = issue(assignees=[dict(login='worker')])
        item = dict(content=dict(url=row['html_url']), id='item', availability=None, status=dict(optionId='TodoID'))
        rows = [dict(data=dict(node=dict(items=dict(nodes=page)))) for page in
                ([dict(id='ignore', content=None)], [item])]
        with patch.object(a, 'gh', return_value=rows), patch.object(a, 'apply_updates') as edits:
            a.sync({'N01-01': row}, dict(number=1, id='p'), fields)
            edits.assert_called_with('p', [('item','AvailabilityID','ClaimedID'),
                                           ('item','StatusID','In ProgressID')])
            item.update(availability=dict(optionId='ClaimedID'), status=dict(optionId='In ProgressID'))
            a.sync({'N01-01': row}, dict(number=1, id='p'), fields)
            edits.assert_called_with('p', [])

    def test_batched_mutations(self):
        def write(query, **values):
            self.assertLessEqual(len(values), 20)
            for name in values:
                self.assertIn('input:$'+name+')', query)
            return {k: dict(projectV2Item=dict(id=v['itemId'])) for k, v in values.items()}
        with patch.object(a, 'graphql', side_effect=write) as call, patch('time.sleep'):
            a.apply_updates('p', [('id'+str(i), 'field', 'option') for i in range(41)])
            self.assertEqual(call.call_count, 3)

    def test_claim_release_and_wrong_worker(self):
        user = dict(login='worker')
        args = SimpleNamespace(task='N01-01', command='claim', agent='Ada',
                               branch='mvp1/N01-01-test', model='model', effort='high')
        free, taken = issue(), issue(assignees=[user])
        with patch.object(a, 'gh', side_effect=[user, free, {}, taken, {}]) as call:
            a.change(args, {'N01-01': free})
            body = call.call_args.args[-1].removeprefix('body=')
            for value in ('Ada', args.branch, 'model', 'high'):
                self.assertIn(value, body)
        args.command = 'release'
        comments = [[dict(user=user, body=body)]]
        with patch.object(a, 'gh', side_effect=[user, taken, comments, {}, free, {}]) as call:
            a.change(args, {'N01-01': taken})
            self.assertIn('DELETE', call.call_args_list[3].args)
        args.agent = 'Other'
        with patch.object(a, 'gh', side_effect=[user, taken, comments]), self.assertRaises(SystemExit):
            a.change(args, {'N01-01': taken})

    def test_reject_blocked_and_racing_claim(self):
        args = SimpleNamespace(task='N01-01', command='claim', agent='Ada', branch='mvp1/N01-01-test')
        with patch.object(a, 'gh', return_value=dict(login='worker')) as call, self.assertRaises(SystemExit):
            a.change(args, {'N01-01': issue(labels=[dict(name='blocked')])})
        self.assertEqual(call.call_count, 1)
        with patch.object(a, 'gh', side_effect=[dict(login='worker'), issue(updated_at='changed')]) as call, \
                self.assertRaises(SystemExit):
            a.change(args, {'N01-01': issue()})
        self.assertEqual(call.call_count, 2)


class TargetedClaimTest(unittest.TestCase):
    def setUp(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / 'ids.json'
        self.args = SimpleNamespace(task='target', command='claim', agent='Ada',
                                    branch='mvp1/target-test', model='model', effort='high')
        self.fields = {'Availability': field('Availability', ['Ready', 'Claimed', 'Blocked']),
                       'Status': field('Status', a.STATUS)}
        self.user = dict(login='worker')
        tasks = {k: dict(repo='strata', deps=deps, locks=[lock]) for k, deps, lock in [
            ('root', [], 'base'), ('dep', ['root'], 'dep'), ('target', ['dep'], 'x'),
            ('peer', [], 'x'), ('other', [], 'y')]}
        tasks['root']['repo'] = 'nephos-platform'
        for mock in (patch.object(a.picker, 'tasks', tasks), patch.object(a, 'issue_cache', return_value=self.path)):
            mock.start()
            self.addCleanup(mock.stop)
        self.rows = {k: issue(k, state='closed' if k in ('root', 'dep') else 'open') for k in tasks}
        self.card = dict(id='card', project=dict(id='p'))

    def test_scope_matches_full_inventory(self):
        keys = a.claim_scope('target')
        self.assertEqual(keys, ['root', 'dep', 'target', 'peer'])
        for key, changes in [('root', dict(state='open')), ('dep', dict(state_reason='not_planned')),
                             ('peer', dict(assignees=[self.user])), ('peer', dict(review=True)),
                             ('other', dict(assignees=[self.user])), ('target', dict(review=True))]:
            with self.subTest(key=key, changes=changes):
                rows = dict(self.rows)
                rows[key] = dict(rows[key], **changes)
                self.assertEqual(a.states(rows)['target'], a.states({k: rows[k] for k in keys})['target'])

    def test_cold_then_warm_claim(self):
        seen = []
        def query(query, **kwargs):
            if 'projectItems' in query:
                return dict(node=dict(projectItems=dict(pageInfo=dict(hasNextPage=False),
                                                        nodes=[dict(project=dict(id='another')), self.card])))
            seen.append(kwargs['ids'])
            nodes = []
            for k in kwargs['ids']:
                row = self.rows[k]
                repo = a.picker.tasks[k]['repo']
                nodes.append(dict(id=k, url=row['html_url'], number=1, updatedAt='time',
                                  body=f'<!-- nx-mvp1:{k} -->', state=row['state'].upper(), stateReason=None,
                                  repository=dict(nameWithOwner=f'{a.OWNER}/{repo}'),
                                  labels=dict(nodes=[], pageInfo=dict(hasNextPage=False)),
                                  assignees=dict(nodes=row['assignees'], pageInfo=dict(hasNextPage=False))))
            return dict(nodes=nodes)

        def cli(*args):
            if args[1] == 'user':
                return self.user
            if args[1].endswith('/assignees'):
                self.rows['target']['assignees'] = [self.user]
            return self.rows['target']

        with patch.object(a, 'load', return_value=self.rows) as load, patch.object(a, 'activity'), \
                patch.object(a, 'graphql', side_effect=query), patch.object(a, 'gh', side_effect=cli), \
                patch.object(a, 'apply_updates') as edits, patch.object(a, 'items') as board_scan:
            for _ in range(2):
                self.rows['target']['assignees'] = []
                a.claim(self.args, dict(id='p'), self.fields)
                edits.assert_called_with('p', [('card', 'AvailabilityID', 'ClaimedID'),
                                               ('card', 'StatusID', 'In ProgressID')])
            load.assert_called_once()
            board_scan.assert_not_called()
            self.assertEqual(seen, [a.claim_scope('target')] * 3)
            self.assertEqual(a.read_ids(self.path), {k: k for k in self.rows})

    def test_fallback_never_repeats_assignment(self):
        self.path.write_text(a.json.dumps({k: k for k in self.rows}))
        self.rows['target']['assignees'] = [self.user]
        for reads in ([None], [self.rows, None], [self.rows, self.rows]):
            with patch.object(a, 'scoped_issues', side_effect=reads), patch.object(a, 'claim_item', return_value=None), \
                    patch.object(a, 'change', return_value='worker') as change, \
                    patch.object(a, 'load', return_value=self.rows), \
                    patch.object(a, 'sync', return_value=('Claimed', 'In Progress')) as sync:
                a.claim(self.args, dict(id='p'), self.fields)
                change.assert_called_once()
                sync.assert_called_once()

    def test_unverified_lookup(self):
        for node in (None, dict(repository=dict(nameWithOwner='other/repo')),
                     dict(repository=dict(nameWithOwner=a.OWNER+'/strata'), body='wrong'),
                     dict(repository=dict(nameWithOwner=a.OWNER+'/strata'), body='<!-- nx-mvp1:target -->',
                          labels=dict(pageInfo=dict(hasNextPage=True)))):
            with patch.object(a, 'graphql', return_value=dict(nodes=[node])):
                self.assertIsNone(a.scoped_issues(['target'], {'target': 'id'}))

    def test_post_claim_conflict(self):
        for key in ('target', 'peer'):
            rows = dict(self.rows, target=issue('target', assignees=[self.user]))
            rows[key] = issue(key, assignees=[dict(login='other')])
            with patch.object(a, 'load', return_value=self.rows), patch.object(a, 'claim_item', return_value=self.card), \
                    patch.object(a, 'change', return_value='worker'), patch.object(a, 'scoped_issues', return_value=rows), \
                    patch.object(a, 'apply_updates'), self.assertRaisesRegex(SystemExit, 'Conflict'):
                a.claim(self.args, dict(id='p'), self.fields)

    def test_large_scope_batches_and_fails_closed(self):
        ids = {str(i): str(i) for i in range(201)}
        tasks = {k: dict(repo='strata') for k in ids}
        def query(query, ids):
            if ids == ['200']:
                raise OSError('network unavailable')
            return dict(nodes=[dict(id=k, url=k, number=int(k), updatedAt='time',
                                    body=f'<!-- nx-mvp1:{k} -->', state='CLOSED', stateReason='COMPLETED',
                                    repository=dict(nameWithOwner=a.OWNER+'/strata'),
                                    labels=dict(nodes=[], pageInfo=dict(hasNextPage=False)),
                                    assignees=dict(nodes=[], pageInfo=dict(hasNextPage=False))) for k in ids])
        with patch.object(a.picker, 'tasks', tasks), patch.object(a, 'graphql', side_effect=query) as call, \
                patch.object(a, 'activity') as activity, self.assertRaises(OSError):
            a.scoped_issues(list(ids), ids)
        self.assertEqual([len(c.kwargs['ids']) for c in call.call_args_list], [100, 100, 1])
        activity.assert_not_called()


class LivePickerTests(unittest.TestCase):
    def test_inventory_and_ready_work(self):
        rows = [
            [issue(body='<!-- nx-mvp1:S01-01 -->', state='closed'),
             issue(number=2, body=None), issue(number=3, body='', pull_request={}),
             issue(number=4, body='', labels=[dict(name='blocked')]),
             issue(number=5, body='', review=True), issue(number=6, body='', state='closed')],
            [issue(number=2, body='task'), issue(number=3, body='<!-- nx-mvp1-gate:LIVE-1 -->'),
             issue(number=4, body='', issue_dependencies_summary={'blocked_by': 1}),
             issue(number=5, body='', assignees=[{'login':'agent'}])],
        ]
        with patch.object(a.picker, 'api', side_effect=rows):
            issues = a.picker.github()
        self.assertEqual(len(issues), 9)
        self.assertNotIn('GH-strata-3', issues)
        self.assertEqual(a.picker.choose(issues, 20, all_repos=True),
                         ['GH-strata-2', 'GH-nephos-platform-2'])
        states = a.states(issues)
        self.assertEqual(set(issues), set(states))
        self.assertEqual(states['GH-nephos-platform-3'][0], 'Automated')
        self.assertEqual(states['GH-strata-6'][0], 'Done')
        self.assertEqual(states['GH-strata-5'][1], 'In Review')
        self.assertEqual(states['GH-nephos-platform-4'][0], 'Blocked')
        with patch.object(a.picker, 'api', side_effect=rows):
            self.assertEqual(set(a.picker.github(project=True)), {'S01-01'})
        self.assertNotIn('GH-strata-2', a.picker.tasks)

    def test_duplicate_or_wrong_repository_still_fails(self):
        row = issue(body='<!-- nx-mvp1:S01-01 -->')
        for pages in (([row, row], []), ([], [row])):
            with patch.object(a.picker, 'api', side_effect=pages), self.assertRaises(SystemExit):
                a.picker.github()
