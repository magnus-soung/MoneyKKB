# MoneyKKB

A Splitwise-like shared-expense tracker for the desktop, written in Rust.
Amounts are stored as whole centavos, so there is no floating-point money anywhere.

- **UI:** Slint
- **Backend:** Supabase (Auth + Postgres with row-level security), free plan
- **HTTP:** reqwest on Tokio, JSON with Serde

## Features

- Sign up and log in with email (email confirmation supported); the session is remembered
- Groups with owner/admin/member roles, joined with expiring invite codes
- Expenses split equally between chosen people or by exact amounts; edit and delete
- Payments between members (settle up); balances show who owes whom
- Leave a group (only when settled up), revoke invite codes, log out

## Setup

### 1. Supabase

1. Create a Supabase project and note the project URL and the publishable key
   (Project Settings > API).
2. Create the base schema: the tables `profiles`, `groups` and `group_members`, their
   row-level-security policies, the `private.is_group_member`, `private.is_group_admin`,
   `private.is_group_owner` and `private.can_view_profile` helper functions, and the trigger
   `moneykkb_add_creator_as_owner` that adds a group's creator as its owner.
   (These are not exported into `sql/` yet.)
3. Run the files in `sql/` in order in the Supabase SQL Editor:
   `02_invites.sql`, `03_expenses.sql`, `04_payments_and_more.sql`, `05_save_expense.sql`.
4. If you use email confirmation, check the Auth settings for the site URL and redirects.

### 2. Configuration

Copy `.env.example` to `.env` and fill in your values:

```
SUPABASE_URL=https://YOUR-PROJECT-ID.supabase.co
SUPABASE_PUBLISHABLE_KEY=your-publishable-key
```

`.env` is ignored by git. Never commit it. The app looks for it in the current folder first and
then in `~/.config/moneykkb/.env`.

### 3. Run

Development:

```bash
cargo run
```

Install for your user (release build, application menu entry):

```bash
bash scripts/install-local.sh
```

This puts the binary in `~/.local/bin/moneykkb`, copies `.env` to `~/.config/moneykkb/.env`
(readable only by you) and adds a MoneyKKB entry to your application menu.

## Where things are

| Path | What it holds |
| --- | --- |
| `src/main.rs` | Startup, login/registration, group list and members |
| `src/extras.rs` | Expenses, balances, payments, invites, leave group, log out, auto-refresh, saved session |
| `src/supabase.rs` | The Supabase client (REST and database functions) |
| `src/auth.rs` | Sign-up and sign-in |
| `src/money.rs` | Amount parsing/formatting and balance maths, with unit tests (`cargo test`) |
| `ui/app-window.slint` | The user interface |
| `sql/` | Database additions, run in order |

## Security notes

- All access control lives in the database (row-level security). Changes to expenses, payments,
  invites and memberships go through `security definer` functions that check who is calling.
- The app only holds the publishable key. Never put a service-role/secret key in `.env`.
- "Remember login" keeps a Supabase refresh token in `~/.config/moneykkb/session` (readable
  only by your user, not encrypted). Log out deletes it.
