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
