-- Any currency code (3 uppercase letters) instead of only PHP, USD and HKD. Requires 06_currencies.sql.
-- A currency is now any 3-letter uppercase code (USD, EUR, JPY, ...). The app offers the list
-- published by the exchange-rate service. Run this whole file once in the Supabase SQL Editor.
-- It requires update 4 (moneykkb_update4.sql) to have been run.

-- 1. Replace the "only PHP, USD, HKD" checks with a "3 uppercase letters" check ----
do $$
declare
  r record;
begin
  for r in
    select c.conrelid::regclass as tbl, c.conname
    from pg_constraint c
    where c.contype = 'c'
      and c.conrelid in ('public.expenses'::regclass, 'public.settlements'::regclass)
      and pg_get_constraintdef(c.oid) like '%PHP%'
  loop
    execute format('alter table %s drop constraint %I', r.tbl, r.conname);
  end loop;
end
$$;

alter table public.expenses
  add constraint expenses_currency_format check (currency ~ '^[A-Z]{3}$'),
  add constraint expenses_original_currency_format
    check (original_currency is null or original_currency ~ '^[A-Z]{3}$');

alter table public.settlements
  add constraint settlements_currency_format check (currency ~ '^[A-Z]{3}$');

-- 2. The functions, with the same checks ---------------------------------------
create or replace function public.save_expense(
  p_expense_id uuid,
  p_group_id uuid,
  p_description text,
  p_amount_cents bigint,
  p_currency text,
  p_paid_by uuid,
  p_split_users uuid[],
  p_split_amounts bigint[],
  p_original_amount_cents bigint,
  p_original_currency text,
  p_fx_rate numeric
)
returns uuid
language plpgsql
security definer
set search_path = ''
as $$
declare
  v_user uuid := auth.uid();
  v_group uuid := p_group_id;
  v_creator uuid;
  v_expense uuid;
  v_desc text := trim(p_description);
  v_count int := coalesce(cardinality(p_split_users), 0);
  v_valid int;
  v_converted boolean := p_original_currency is not null;
begin
  if v_user is null then
    raise exception 'Not logged in';
  end if;

  if p_expense_id is not null then
    select e.group_id, e.created_by into v_group, v_creator
    from public.expenses e
    where e.id = p_expense_id;

    if v_group is null then
      raise exception 'Expense not found';
    end if;

    if v_creator <> v_user and not private.is_group_admin(v_group) then
      raise exception 'Only the person who added the expense or a group admin can edit it';
    end if;
  end if;

  if not private.is_group_member(v_group) then
    raise exception 'You are not a member of this group';
  end if;

  if v_desc is null or char_length(v_desc) = 0 or char_length(v_desc) > 100 then
    raise exception 'Description must be 1 to 100 characters';
  end if;

  if p_amount_cents is null or p_amount_cents <= 0 then
    raise exception 'Amount must be greater than zero';
  end if;

  if p_currency is null or p_currency !~ '^[A-Z]{3}$' then
    raise exception 'Unsupported currency';
  end if;

  if v_converted then
    if p_original_currency !~ '^[A-Z]{3}$' or p_original_currency = p_currency then
      raise exception 'Invalid original currency';
    end if;

    if p_original_amount_cents is null or p_original_amount_cents <= 0
       or p_fx_rate is null or p_fx_rate <= 0 then
      raise exception 'Invalid exchange rate information';
    end if;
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

  if p_split_amounts is not null then
    if coalesce(cardinality(p_split_amounts), 0) <> v_count then
      raise exception 'Every person in the split needs an amount';
    end if;

    if exists (select 1 from unnest(p_split_amounts) as a where a is null or a < 0) then
      raise exception 'Amounts cannot be negative';
    end if;

    if (select sum(a) from unnest(p_split_amounts) as a) <> p_amount_cents then
      raise exception 'The shares must add up to the total amount';
    end if;
  end if;

  -- The payer and everyone in the split must be members of this group.
  select count(*) into v_valid
  from public.group_members gm
  where gm.group_id = v_group
    and gm.user_id = any (array_append(p_split_users, p_paid_by));

  if v_valid <> (select count(distinct u)
                 from unnest(array_append(p_split_users, p_paid_by)) as u) then
    raise exception 'Everyone in the expense must be a member of the group';
  end if;

  if p_expense_id is null then
    insert into public.expenses
      (group_id, description, amount_cents, currency, paid_by, created_by,
       original_amount_cents, original_currency, fx_rate)
    values
      (v_group, v_desc, p_amount_cents, p_currency, p_paid_by, v_user,
       case when v_converted then p_original_amount_cents end,
       case when v_converted then p_original_currency end,
       case when v_converted then p_fx_rate end)
    returning id into v_expense;
  else
    update public.expenses
    set description = v_desc,
        amount_cents = p_amount_cents,
        currency = p_currency,
        paid_by = p_paid_by,
        original_amount_cents = case when v_converted then p_original_amount_cents end,
        original_currency = case when v_converted then p_original_currency end,
        fx_rate = case when v_converted then p_fx_rate end
    where id = p_expense_id;

    delete from public.expense_splits where expense_id = p_expense_id;
    v_expense := p_expense_id;
  end if;

  if p_split_amounts is null then
    -- Equal split in whole centavos; leftover centavos go to the first people in the list.
    insert into public.expense_splits (expense_id, group_id, user_id, amount_cents)
    select
      v_expense,
      v_group,
      s.user_id,
      (p_amount_cents / v_count)
        + case when s.n <= (p_amount_cents % v_count) then 1 else 0 end
    from unnest(p_split_users) with ordinality as s(user_id, n);
  else
    insert into public.expense_splits (expense_id, group_id, user_id, amount_cents)
    select v_expense, v_group, s.user_id, s.amount
    from unnest(p_split_users, p_split_amounts) as s(user_id, amount);
  end if;

  return v_expense;
end;
$$;

create or replace function public.add_settlement(
  p_group_id uuid,
  p_from uuid,
  p_to uuid,
  p_amount_cents bigint,
  p_currency text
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

  if p_currency is null or p_currency !~ '^[A-Z]{3}$' then
    raise exception 'Unsupported currency';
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

  insert into public.settlements (group_id, from_user, to_user, amount_cents, currency, created_by)
  values (p_group_id, p_from, p_to, p_amount_cents, p_currency, v_user)
  returning id into v_id;

  return v_id;
end;
$$;

-- 3. Same permissions as before (the function signatures did not change) -------
revoke all on function public.save_expense(uuid, uuid, text, bigint, text, uuid, uuid[], bigint[], bigint, text, numeric) from public, anon;
revoke all on function public.add_settlement(uuid, uuid, uuid, bigint, text) from public, anon;
grant execute on function public.save_expense(uuid, uuid, text, bigint, text, uuid, uuid[], bigint[], bigint, text, numeric) to authenticated;
grant execute on function public.add_settlement(uuid, uuid, uuid, bigint, text) to authenticated;

-- 4. Check: should list the three new format checks and nothing that mentions PHP ---
select c.conrelid::regclass as table_name, c.conname, pg_get_constraintdef(c.oid) as definition
from pg_constraint c
where c.contype = 'c'
  and c.conrelid in ('public.expenses'::regclass, 'public.settlements'::regclass)
  and (c.conname like '%currency%' or pg_get_constraintdef(c.oid) like '%currency%')
order by 1, 2;
