-- Payments (settle up), delete expense, revoke invites, leave group.
-- Requires 03_expenses.sql.

-- 1. Payments between members -------------------------------------------------
create table public.settlements (
  id uuid primary key default gen_random_uuid(),
  group_id uuid not null references public.groups(id) on delete cascade,
  from_user uuid not null,
  to_user uuid not null,
  amount_cents bigint not null check (amount_cents > 0),
  created_by uuid not null,
  created_at timestamptz not null default now(),
  check (from_user <> to_user)
);

create index settlements_group_id_idx on public.settlements (group_id, created_at desc);

alter table public.settlements enable row level security;

create policy settlements_select_members
on public.settlements
for select
to authenticated
using (private.is_group_member(group_id));

revoke insert, update, delete on public.settlements from anon, authenticated;
grant select on public.settlements to authenticated;

-- 2. Record a payment ---------------------------------------------------------
create or replace function public.add_settlement(
  p_group_id uuid,
  p_from uuid,
  p_to uuid,
  p_amount_cents bigint
)
returns uuid
language plpgsql
security definer
set search_path = ''
as $$
declare
  v_user uuid := auth.uid();
  v_id uuid;
  v_valid int;
begin
  if v_user is null then
    raise exception 'Not logged in';
  end if;

  if not private.is_group_member(p_group_id) then
    raise exception 'You are not a member of this group';
  end if;

  if p_amount_cents is null or p_amount_cents <= 0 then
    raise exception 'Amount must be greater than zero';
  end if;

  if p_from is null or p_to is null or p_from = p_to then
    raise exception 'Choose two different people';
  end if;

  select count(*) into v_valid
  from public.group_members gm
  where gm.group_id = p_group_id
    and gm.user_id in (p_from, p_to);

  if v_valid <> 2 then
    raise exception 'Both people must be members of the group';
  end if;

  insert into public.settlements (group_id, from_user, to_user, amount_cents, created_by)
  values (p_group_id, p_from, p_to, p_amount_cents, v_user)
  returning id into v_id;

  return v_id;
end;
$$;

-- 3. Delete an expense (the person who added it, or a group admin) ------------
create or replace function public.delete_expense(p_expense_id uuid)
returns void
language plpgsql
security definer
set search_path = ''
as $$
declare
  v_user uuid := auth.uid();
  v_group uuid;
  v_creator uuid;
begin
  if v_user is null then
    raise exception 'Not logged in';
  end if;

  select e.group_id, e.created_by into v_group, v_creator
  from public.expenses e
  where e.id = p_expense_id;

  if v_group is null then
    raise exception 'Expense not found';
  end if;

  if not private.is_group_member(v_group) then
    raise exception 'You are not a member of this group';
  end if;

  if v_creator <> v_user and not private.is_group_admin(v_group) then
    raise exception 'Only the person who added the expense or a group admin can delete it';
  end if;

  delete from public.expenses where id = p_expense_id;
end;
$$;

-- 4. Revoke every active invite code of a group (admins only) -----------------
create or replace function public.revoke_group_invites(p_group_id uuid)
returns int
language plpgsql
security definer
set search_path = ''
as $$
declare
  v_count int;
begin
  if auth.uid() is null then
    raise exception 'Not logged in';
  end if;

  if not private.is_group_admin(p_group_id) then
    raise exception 'Only group admins can revoke invites';
  end if;

  update public.group_invites
  set revoked = true
  where group_id = p_group_id
    and not revoked
    and expires_at > now();

  get diagnostics v_count = row_count;
  return v_count;
end;
$$;

-- 5. Leave a group (not the owner, and only when settled up) ------------------
create or replace function public.leave_group(p_group_id uuid)
returns void
language plpgsql
security definer
set search_path = ''
as $$
declare
  v_user uuid := auth.uid();
  v_role text;
  v_balance numeric;
begin
  if v_user is null then
    raise exception 'Not logged in';
  end if;

  select gm.role into v_role
  from public.group_members gm
  where gm.group_id = p_group_id and gm.user_id = v_user;

  if v_role is null then
    raise exception 'You are not a member of this group';
  end if;

  if v_role = 'owner' then
    raise exception 'The owner cannot leave the group';
  end if;

  select
      coalesce((select sum(e.amount_cents) from public.expenses e
                where e.group_id = p_group_id and e.paid_by = v_user), 0)
    - coalesce((select sum(s.amount_cents) from public.expense_splits s
                where s.group_id = p_group_id and s.user_id = v_user), 0)
    + coalesce((select sum(t.amount_cents) from public.settlements t
                where t.group_id = p_group_id and t.from_user = v_user), 0)
    - coalesce((select sum(t.amount_cents) from public.settlements t
                where t.group_id = p_group_id and t.to_user = v_user), 0)
  into v_balance;

  if v_balance <> 0 then
    raise exception 'Settle up before leaving the group';
  end if;

  delete from public.group_members
  where group_id = p_group_id and user_id = v_user;
end;
$$;

-- 6. Only logged-in users may call these functions ----------------------------
revoke all on function public.add_settlement(uuid, uuid, uuid, bigint) from public, anon;
revoke all on function public.delete_expense(uuid) from public, anon;
revoke all on function public.revoke_group_invites(uuid) from public, anon;
revoke all on function public.leave_group(uuid) from public, anon;

grant execute on function public.add_settlement(uuid, uuid, uuid, bigint) to authenticated;
grant execute on function public.delete_expense(uuid) to authenticated;
grant execute on function public.revoke_group_invites(uuid) to authenticated;
grant execute on function public.leave_group(uuid) to authenticated;

-- 7. Check (should return 1 table and 4 functions) ----------------------------
select 'table' as kind, table_name as name
from information_schema.tables
where table_schema = 'public' and table_name = 'settlements'
union all
select 'function', routine_name
from information_schema.routines
where routine_schema = 'public'
  and routine_name in ('add_settlement', 'delete_expense', 'revoke_group_invites', 'leave_group');
