-- MoneyKKB base schema: profiles, groups and group_members, their helper functions,
-- row-level-security policies and triggers. Run this first, then 02 to 07.
-- Written from an export of the working database (tables, constraints, policies, grants,
-- triggers and functions). The two `grant ... private` lines are not part of that export:
-- they are what lets logged-in users call the helper functions from the policies.
-- Check them against your project with 3_check_private_grants.sql if you rebuild from this file.

-- 1. Tables ------------------------------------------------------------------------
create table public.profiles (
  id uuid primary key references auth.users (id) on delete cascade,
  display_name text not null default '',
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table public.groups (
  id uuid primary key default gen_random_uuid(),
  name text not null
    check (char_length(btrim(name)) >= 1 and char_length(btrim(name)) <= 80),
  currency text not null default 'PHP'
    check (currency ~ '^[A-Z]{3}$'),
  created_by uuid not null references auth.users (id) on delete cascade,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table public.group_members (
  group_id uuid not null references public.groups (id) on delete cascade,
  user_id uuid not null references auth.users (id) on delete cascade,
  role text not null default 'member'
    check (role in ('owner', 'admin', 'member')),
  joined_at timestamptz not null default now(),
  primary key (group_id, user_id)
);

-- 2. Helper functions used by the policies (they live in the private schema) -------------
create schema if not exists private;
grant usage on schema private to authenticated;

create or replace function private.is_group_member(_group_id uuid)
returns boolean
language sql
stable
security definer
set search_path = ''
as $$
    select exists (
        select 1
        from public.group_members gm
        where gm.group_id = _group_id
        and gm.user_id = (select auth.uid())
    );
$$;

create or replace function private.is_group_admin(_group_id uuid)
returns boolean
language sql
stable
security definer
set search_path = ''
as $$
    select exists (
        select 1
        from public.group_members gm
        where gm.group_id = _group_id
        and gm.user_id = (select auth.uid())
        and gm.role in ('owner', 'admin')
    );
$$;

create or replace function private.is_group_owner(_group_id uuid)
returns boolean
language sql
stable
security definer
set search_path = ''
as $$
    select exists (
        select 1
        from public.group_members gm
        where gm.group_id = _group_id
        and gm.user_id = (select auth.uid())
        and gm.role = 'owner'
    );
$$;

create or replace function private.can_view_profile(_profile_id uuid)
returns boolean
language sql
stable
security definer
set search_path = ''
as $$
    select
        _profile_id = (select auth.uid())
        or exists (
            select 1
            from public.group_members mine
            join public.group_members others
                on mine.group_id = others.group_id
            where mine.user_id = (select auth.uid())
            and others.user_id = _profile_id
        );
$$;

grant execute on function private.is_group_member(uuid) to authenticated;
grant execute on function private.is_group_admin(uuid) to authenticated;
grant execute on function private.is_group_owner(uuid) to authenticated;
grant execute on function private.can_view_profile(uuid) to authenticated;

-- 3. Trigger functions --------------------------------------------------------------
-- Makes the creator of a group its owner. The app never inserts the owner itself.
create or replace function private.add_group_creator_as_owner()
returns trigger
language plpgsql
security definer
set search_path = ''
as $$
begin
    insert into public.group_members (
        group_id,
        user_id,
        role
    )
    values (
        new.id,
        new.created_by,
        'owner'
    );

    return new;
end;
$$;

-- Creates a profile for every new user (display name from sign-up, else the part of the
-- email before the @, else "User").
create or replace function public.handle_new_user()
returns trigger
language plpgsql
security definer
set search_path = ''
as $$
begin
    insert into public.profiles (id, display_name)
    values (
        new.id,
        coalesce(
            nullif(btrim(new.raw_user_meta_data ->> 'display_name'), ''),
            nullif(split_part(coalesce(new.email, ''), '@', 1), ''),
            'User'
        )
    )
    on conflict (id) do nothing;

    return new;
end;
$$;

-- 4. Triggers -------------------------------------------------------------------------
create trigger moneykkb_on_auth_user_created
after insert on auth.users
for each row execute function public.handle_new_user();

create trigger moneykkb_add_creator_as_owner
after insert on public.groups
for each row execute function private.add_group_creator_as_owner();

-- 5. Row-level security and permissions -------------------------------------------------
alter table public.profiles enable row level security;
alter table public.groups enable row level security;
alter table public.group_members enable row level security;

-- Start from nothing, then give logged-in users exactly what the app needs.
revoke all on public.profiles, public.groups, public.group_members from anon, authenticated;

grant select, update on public.profiles to authenticated;
grant select, insert, update, delete on public.groups to authenticated;
grant select, insert, delete on public.group_members to authenticated;

-- profiles: you can see yourself and people you share a group with; you can edit only yourself.
create policy profiles_select_shared
on public.profiles
for select
to authenticated
using (private.can_view_profile(id));

create policy profiles_update_own
on public.profiles
for update
to authenticated
using (id = (select auth.uid()))
with check (id = (select auth.uid()));

-- groups: members can see their groups; you can also see groups you created (needed so that
-- a new group can be read back before the trigger has added you as a member).
create policy groups_select_members
on public.groups
for select
to authenticated
using (private.is_group_member(id));

create policy groups_select_creator
on public.groups
for select
to authenticated
using (created_by = (select auth.uid()));

create policy groups_insert_own
on public.groups
for insert
to authenticated
with check (created_by = (select auth.uid()));

create policy groups_update_admin
on public.groups
for update
to authenticated
using (private.is_group_admin(id))
with check (private.is_group_admin(id));

create policy groups_delete_owner
on public.groups
for delete
to authenticated
using (private.is_group_owner(id));

-- group_members: members see each other; admins can add and remove regular members.
create policy group_members_select_members
on public.group_members
for select
to authenticated
using (private.is_group_member(group_id));

create policy group_members_insert_admin
on public.group_members
for insert
to authenticated
with check (private.is_group_admin(group_id) and role = 'member');

create policy group_members_delete_admin
on public.group_members
for delete
to authenticated
using (private.is_group_admin(group_id) and role = 'member');
