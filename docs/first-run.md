# First run

After installing the server with [Docker](deploy-with-docker.md) or
[Nix](deploy-with-nix.md), create the admin account and the league. The first
account created becomes the admin, so create it before sharing the address.

1. Open the site and create the admin account.
2. Create the league, then your team. You are the league's commissioner.
3. After the NFL data has synced, add the first FanDuel salaries as described in
   [Weekly tasks](#weekly-tasks). The last sync times are under
   **More > Admin Tools > NFL Data Admin > nflverse data**.
4. Set [`base_url`](configuration.md#public-url) to the server's public address,
   which is used in invite links, and restart the server. With Docker, see
   [HTTPS and network access](deploy-with-docker.md#https-and-network-access).
5. Invite the other members under **More > Invites**. If
   [email](configuration.md#email) is not configured, copy the link shown after
   each invite and send it yourself.

Live scores need no setup. A free [Tank01](nfl-data-sources.md#tank01) key is optional.
It loads the salaries each week and adds projected points in the playoffs.

## Weekly tasks

Lineups can only include players with a salary, so each week needs its FanDuel
salaries before its first contest starts.

### With a Tank01 key

The salaries load automatically, from Tuesday to Saturday, once the previous week
has official stats. The admin only matches the players that could not be matched to
the NFL data automatically:

1. Open **More > Admin Tools > NFL Data Admin > Salary imports** and select the
   week.
2. Match any players listed under **Unmatched players**.

In the weeks of Thanksgiving and Christmas, also upload the salary file. Tank01's
salaries for the holiday games can differ from FanDuel's.

### Upload a salary file

On a server without a Tank01 key, the admin uploads the FanDuel salary file each
week. With a key, the FanDuel upload replaces Tank01's salaries for that week, and the
week's page lists the differences.

1. Download the FanDuel player list for the coming week as a CSV file.
2. Open **More > Admin Tools > NFL Data Admin > Salary imports**.
3. Check the week number, choose the file and select
   **Upload salaries**.
4. Match any players listed under **Unmatched players**. These could not
   be matched to the NFL data automatically.

Live scoring follows the latest week with salaries, so upload the next week's
salaries only after the current week has official stats.
