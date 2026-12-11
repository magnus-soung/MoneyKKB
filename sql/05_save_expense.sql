-- Save expenses with chosen people or exact amounts (create and edit), delete a payment.
-- Requires 04_payments_and_more.sql.

-- 1. Create or edit an expense -------------------------------------------------
-- p_expense_id    null = new expense, otherwise the expense to edit
-- p_split_users   who shares the expense
-- p_split_amounts null = split equally, otherwise one amount (centavos) per person
create or replace function public.save_expense(
  p_expense_id uuid,
  p_group_id uuid,
  p_description text,
  p_amount_cents bigint,
  p_paid_by uuid,
  p_split_users uuid[],
  p_split_amounts bigint[]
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
    insert into public.expenses (group_id, description, amount_cents, paid_by, created_by)
    values (v_group, v_desc, p_amount_cents, p_paid_by, v_user)
    returning id into v_expense;
  else
    update public.expenses
    set description = v_desc,
        amount_cents = p_amount_cents,
        paid_by = p_paid_by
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

-- 2. Delete a payment (the person who recorded it, or a group admin) -----------
create or replace function public.delete_settlement(p_settlement_id uuid)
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

  select t.group_id, t.created_by into v_group, v_creator
  from public.settlements t
  where t.id = p_settlement_id;

  if v_group is null then
    raise exception 'Payment not found';
  end if;

  if not private.is_group_member(v_group) then
    raise exception 'You are not a member of this group';
  end if;

  if v_creator <> v_user and not private.is_group_admin(v_group) then
    raise exception 'Only the person who recorded the payment or a group admin can delete it';
  end if;

  delete from public.settlements where id = p_settlement_id;
end;
$$;

-- 3. Only logged-in users may call these functions ------------------------------
revoke all on function public.save_expense(uuid, uuid, text, bigint, uuid, uuid[], bigint[]) from public, anon;
revoke all on function public.delete_settlement(uuid) from public, anon;

grant execute on function public.save_expense(uuid, uuid, text, bigint, uuid, uuid[], bigint[]) to authenticated;
grant execute on function public.delete_settlement(uuid) to authenticated;

-- 4. Check (should return 2 rows) -----------------------------------------------
select routine_name
from information_schema.routines
where routine_schema = 'public'
  and routine_name in ('save_expense', 'delete_settlement');
