-- Expenses and their splits. Amounts are whole centavos (250.50 pesos = 25050).
-- Requires the base schema (groups, group_members, private.is_group_member).

create table public.expenses (
  id uuid primary key default gen_random_uuid(),
  group_id uuid not null references public.groups(id) on delete cascade,
  description text not null check (char_length(description) between 1 and 100),
  amount_cents bigint not null check (amount_cents > 0),
  paid_by uuid not null,
  created_by uuid not null,
  created_at timestamptz not null default now()
);

create table public.expense_splits (
  expense_id uuid not null references public.expenses(id) on delete cascade,
  group_id uuid not null references public.groups(id) on delete cascade,
  user_id uuid not null,
  amount_cents bigint not null check (amount_cents >= 0),
  primary key (expense_id, user_id)
);

create index expenses_group_id_idx on public.expenses (group_id, created_at desc);
create index expense_splits_group_id_idx on public.expense_splits (group_id);

alter table public.expenses enable row level security;
alter table public.expense_splits enable row level security;

-- Group members can read their group's expenses and splits.
-- Changes go through functions only (add_expense here, save_expense in 05).
create policy expenses_select_members
on public.expenses
for select
to authenticated
using (private.is_group_member(group_id));

create policy expense_splits_select_members
on public.expense_splits
for select
to authenticated
using (private.is_group_member(group_id));

revoke insert, update, delete on public.expenses from anon, authenticated;
revoke insert, update, delete on public.expense_splits from anon, authenticated;

grant select on public.expenses to authenticated;
grant select on public.expense_splits to authenticated;

create or replace function public.add_expense(
  p_group_id uuid,
  p_description text,
  p_amount_cents bigint,
  p_paid_by uuid,
  p_split_users uuid[]
)
returns uuid
language plpgsql
security definer
set search_path = ''
as $$
declare
  v_user uuid := auth.uid();
  v_expense uuid;
  v_desc text := trim(p_description);
  v_count int := coalesce(cardinality(p_split_users), 0);
  v_valid int;
begin
  if v_user is null then
    raise exception 'Not logged in';
  end if;

  if not private.is_group_member(p_group_id) then
    raise exception 'You are not a member of this group';
  end if;

  if v_desc is null or char_length(v_desc) = 0 or char_length(v_desc) > 100 then
    raise exception 'Description must be 1 to 100 characters';
  end if;

  if p_amount_cents is null or p_amount_cents <= 0 then
    raise exception 'Amount must be greater than zero';
  end if;

  if p_paid_by is null then
    raise exception 'Choose who paid';
  end if;

  if v_count = 0 then
    raise exception 'Choose at least one person to split with';
  end if;

  if (select count(distinct u) from unnest(p_split_users) as u) <> v_count then
    raise exception 'The same person appears twice in the split';
  end if;

  select count(*) into v_valid
  from public.group_members gm
  where gm.group_id = p_group_id
    and gm.user_id = any (array_append(p_split_users, p_paid_by));

  if v_valid <> (select count(distinct u)
                 from unnest(array_append(p_split_users, p_paid_by)) as u) then
    raise exception 'Everyone in the expense must be a member of the group';
  end if;

  insert into public.expenses (group_id, description, amount_cents, paid_by, created_by)
  values (p_group_id, v_desc, p_amount_cents, p_paid_by, v_user)
  returning id into v_expense;

  -- Equal split in whole centavos. Leftover centavos go to the first people in the list.
  insert into public.expense_splits (expense_id, group_id, user_id, amount_cents)
  select
    v_expense,
    p_group_id,
    s.user_id,
    (p_amount_cents / v_count)
      + case when s.n <= (p_amount_cents % v_count) then 1 else 0 end
  from unnest(p_split_users) with ordinality as s(user_id, n);

  return v_expense;
end;
$$;

revoke all on function public.add_expense(uuid, text, bigint, uuid, uuid[]) from public, anon;
grant execute on function public.add_expense(uuid, text, bigint, uuid, uuid[]) to authenticated;
