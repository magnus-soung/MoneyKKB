-- Invite codes: a table plus functions to create a code and to join with one.
-- Requires the base schema (groups, group_members, private.is_group_admin).

create table public.group_invites (
  id uuid primary key default gen_random_uuid(),
  group_id uuid not null references public.groups(id) on delete cascade,
  code text not null unique,
  created_by uuid not null,
  created_at timestamptz not null default now(),
  expires_at timestamptz not null,
  revoked boolean not null default false
);

alter table public.group_invites enable row level security;

-- Only admins/owners of the group can see its invite codes.
-- There is no insert/update/delete policy on purpose: all changes go through the functions.
create policy group_invites_select_admin
on public.group_invites
for select
to authenticated
using (private.is_group_admin(group_id));

-- Creates a random invite code for a group. Only admins/owners can do this.
create or replace function public.create_group_invite(p_group_id uuid, p_days int default 7)
returns text
language plpgsql
security definer
set search_path = ''
as $$
declare
  v_user uuid := auth.uid();
  v_code text := substr(replace(gen_random_uuid()::text, '-', ''), 1, 16);
begin
  if v_user is null then
    raise exception 'Not logged in';
  end if;

  if not private.is_group_admin(p_group_id) then
    raise exception 'Only group admins can create invites';
  end if;

  insert into public.group_invites (group_id, code, created_by, expires_at)
  values (p_group_id, v_code, v_user, now() + make_interval(days => p_days));

  return v_code;
end;
$$;

-- Joins the logged-in user to the group that owns a valid invite code.
create or replace function public.join_group_with_code(p_code text)
returns uuid
language plpgsql
security definer
set search_path = ''
as $$
declare
  v_user uuid := auth.uid();
  v_group uuid;
begin
  if v_user is null then
    raise exception 'Not logged in';
  end if;

  select group_id into v_group
  from public.group_invites
  where code = lower(trim(p_code))
    and not revoked
    and expires_at > now();

  if v_group is null then
    raise exception 'Invalid or expired invite code';
  end if;

  insert into public.group_members (group_id, user_id, role)
  values (v_group, v_user, 'member')
  on conflict do nothing;

  return v_group;
end;
$$;

revoke all on function public.create_group_invite(uuid, int) from public, anon;
revoke all on function public.join_group_with_code(text) from public, anon;
grant execute on function public.create_group_invite(uuid, int) to authenticated;
grant execute on function public.join_group_with_code(text) to authenticated;
