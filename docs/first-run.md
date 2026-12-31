# First run

After installing the server with [Docker](deploy-with-docker.md) or
[Nix](deploy-with-nix.md), create the admin account and the league. The first
account created becomes the admin, so create it before sharing the address.

1. Open the site and create the admin account.
2. Create the league, then your team. You are the league's commissioner.
3. After the NFL data has synced, upload the first FanDuel salary file as
   described in [Weekly tasks](#weekly-tasks). The last sync times are under
   **More > Admin Tools > NFL Data Admin > nflverse data**.
4. Set [`base_url`](configuration.md#public-url) to the server's public address,
   which is used in invite links, and restart the server. With Docker, see
   [HTTPS and network access](deploy-with-docker.md#https-and-network-access).
5. Invite the other members under **More > Invites**. If
   [email](configuration.md#email) is not configured, copy the link shown after
   each invite and send it yourself.

Live scores need no setup. A free [Tank01](nfl-data-sources.md#tank01) key is optional
and adds projected points in the playoffs.

## Weekly tasks

Upload the FanDuel salary file each week, before the week's first contest
starts. Lineups can only include players with a salary. Only the admin can
upload the file.

1. Download the FanDuel player list for the coming week as a CSV file.
2. Open **More > Admin Tools > NFL Data Admin > Salary imports**.
3. Check the week number, choose the file and select
   **Import and apply salaries**.
4. Link any players listed under **Unresolved FanDuel players**. These could not
   be matched to the NFL data automatically.

Live scoring follows the latest week with salaries, so import the next week's
file only after the current week has official stats.
