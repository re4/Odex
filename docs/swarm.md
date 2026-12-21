# Swarm Mode

Use a swarm for work you can divide into independent tasks. The current chat becomes the team lead. Each worker runs in a separate thread.

## Start a team

1. Open a project or chat and select **Swarm** beside **Plan** in the composer. You can also type `/swarm Review the checkout flow and identify missing tests`.
2. Choose **Explore**, **Build** or **Review**. Rename the roles, select a model for each worker and add any specific assignments. Blank assignments go to the lead for planning. If planning fails, workers use their roles and the objective.
3. Choose how many workers can run at once. A single slot runs tasks in order and reduces model server load.
4. Select **Start swarm**. The lead collects reports, notes disagreements and returns a summary in the original chat.

The objective is text only. Include the relevant paths and constraints. Workers receive the objective, their assignment and a shared board with other assignments and report excerpts. They do not inherit the full chat transcript. Choose models that can receive this project information.

## Use a team on a goal

Open **Goal** beside **Plan**, choose 2–8 workers under **Swarm**, then select **Start goal**. This works with ordinary goals and with **Persistent mode**. Select the worker count beside the goal to open the team board.

```text
/goal --persistent --swarm=3 --tokens 200k Add save slots and verify that an interrupted save preserves the old game.
```

At each goal step, workers use the lead’s model to inspect the objective and latest progress in parallel. The first two look for relevant code and tests. A third reviews gaps. The lead receives the reports and makes the edits. Workers stay read-only even when the lead has Full access. They cannot delegate further.

The time and token budgets cover the whole team. Parallel requests already in flight can finish after the budget runs out. Start with two workers on a small model server. Use `--swarm` for three, `--swarm=N` for a specific count or `--no-swarm` to switch the team off. If a previous editing swarm has changes to combine, finish that work or start a fresh chat first.

## Coordinate work

- The task board shows the queue, active workers, reports and approvals. Choose **Open worker** to inspect a thread. Use **Team lead** to return.
- Send a note to one worker, the lead or everyone. A worker receives messages between model calls and checks again before finishing. The lead reviews recent team messages when preparing the summary. All messages are visible to you in the dashboard.
- Workers can use `swarm_board` and `swarm_message`. **Allow nested delegation** adds `swarm_delegate` to the initial workers. Each can queue up to two read-only specialists using its model. Specialists report to the lead and cannot delegate again.
- Start with 1–8 workers and 1–8 parallel slots. All workers share the same limit, including specialists. A run accepts up to 16 tasks and 96 messages.
- Cancel an individual task with its stop button. **Stop swarm** interrupts the lead, running workers and queued tasks. Stopping preserves existing edits in worker worktrees.

The Swarm panel retains the latest board for each lead. Reopening an interrupted run shows a stopped board. Starting a new swarm replaces the board and keeps earlier worker threads accessible from the conversation.

## Review edits

Workers start read-only. To allow edits, choose a writable Git project with a commit and check **Edit** for each editor. The editor uses Auto permissions in a separate Git worktree created from the lead’s starting commit. Save any changes the editors need in a commit before starting. Read-only workers inspect the lead’s checkout.

Review each editor’s worktree before selecting **Combine changes**. This includes current untracked files that Git does not ignore. A clean destination at the original commit and unchanged worker branches are required. Git merges compatible changes, including separate edits in the same file. If Git reports a conflict, Odex leaves the destination untouched and identifies the affected files for manual review.

The combined changes stay unstaged. Review the diff, run your checks and commit when ready.
