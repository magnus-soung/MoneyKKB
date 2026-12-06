// Extra features built on top of the core app:
// payments (settle up), deleting expenses, revoking invite codes, leaving a group and logging out.
// This module also owns the expense form, the expense list and the balances list,
// because they now know about the chosen payer, payments and local dates.

use crate::supabase::{GroupRecord, Supabase};
use crate::{
    BalanceSummary, ExpenseSummary, Group, GroupSummary, MainWindow, build_group_summaries, money,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

// Everything the handlers below need from main.rs.
pub(crate) struct Shared {
    pub(crate) supabase: Supabase,
    pub(crate) groups: Arc<Mutex<Vec<Group>>>,
    pub(crate) access_token: Arc<Mutex<Option<String>>>,
    pub(crate) refresh_token: Arc<Mutex<Option<String>>>,
    pub(crate) user_id: Arc<Mutex<Option<String>>>,
    pub(crate) selected_group: Rc<RefCell<Option<usize>>>,
    pub(crate) group_model: Rc<VecModel<GroupSummary>>,
    pub(crate) member_model: Rc<VecModel<SharedString>>,
}

// Member labels look like "name (role)"; this keeps only the name.
fn display_name(label: &str) -> String {
    match label.rsplit_once(" (") {
        Some((name, _)) => name.to_string(),
        None => label.to_string(),
    }
}

// The name of a member of this group, or "Former member" if they are gone.
fn name_of(group: &Group, user_id: &str) -> String {
    group
        .member_ids
        .iter()
        .position(|id| id == user_id)
        .and_then(|position| group.members.get(position))
        .map(|label| display_name(label))
        .unwrap_or_else(|| "Former member".to_string())
}

// Turns a Supabase timestamp (UTC) into a date in the computer's own time zone.
fn local_date(timestamp: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(timestamp) {
        Ok(time) => time
            .with_timezone(&chrono::Local)
            .format("%b %-d, %Y")
            .to_string(),
        Err(_) => timestamp.chars().take(10).collect(),
    }
}

// Replaces the group list in the app with freshly loaded groups.
fn show_loaded_groups(
    ui: &MainWindow,
    groups: &Arc<Mutex<Vec<Group>>>,
    records: Vec<GroupRecord>,
    counts: &HashMap<String, usize>,
) {
    let loaded: Vec<Group> = records
        .into_iter()
        .map(|record| {
            let member_count = counts.get(&record.id).copied().unwrap_or(0);
            Group {
                id: record.id,
                name: record.name,
                members: Vec::new(),
                member_ids: Vec::new(),
                member_count,
            }
        })
        .collect();

    let summaries = build_group_summaries(&loaded);
    *groups.lock().unwrap() = loaded;

    let model = ui.get_groups();
    if let Some(vec_model) = model.as_any().downcast_ref::<VecModel<GroupSummary>>() {
        vec_model.set_vec(summaries);
    }
}

pub(crate) fn install(ui: &MainWindow, shared: Shared) {
    let Shared {
        supabase,
        groups,
        access_token,
        refresh_token,
        user_id,
        selected_group,
        group_model,
        member_model,
    } = shared;

    // ADD AN EXPENSE (split equally between all members; the payer can be chosen)
    ui.on_add_expense({
        let supabase = supabase.clone();
        let groups = groups.clone();
        let access_token = access_token.clone();
        let user_id = user_id.clone();
        let selected_group = selected_group.clone();
        let ui_weak = ui.as_weak();

        move |input_description, input_amount, payer_choice| {
            let description = input_description.to_string().trim().to_string();

            if description.is_empty() || description.chars().count() > 100 {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status("The description must be 1 to 100 characters.".into());
                }
                return;
            }

            let amount_cents = match money::parse_pesos_to_cents(&input_amount.to_string()) {
                Ok(cents) => cents,
                Err(message) => {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_status(message.into());
                    }
                    return;
                }
            };

            let Some(group_index) = *selected_group.borrow() else {
                return;
            };

            let (group_id, member_ids) = {
                let records = groups.lock().unwrap();

                let Some(group) = records.get(group_index) else {
                    return;
                };

                (group.id.clone(), group.member_ids.clone())
            };

            if member_ids.is_empty() {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status("Members are still loading. Try again in a moment.".into());
                }
                return;
            }

            let token = access_token.lock().unwrap().clone();
            let me = user_id.lock().unwrap().clone();

            // -1 means "me"; any other number is a position in the member list.
            let payer = if payer_choice >= 0 {
                member_ids.get(payer_choice as usize).cloned()
            } else {
                me
            };

            let (Some(token), Some(payer)) = (token, payer) else {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status("You are not logged in, or the payer is unknown.".into());
                }
                return;
            };

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status("Saving expense...".into());
            }

            let supabase = supabase.clone();
            let ui_weak = ui_weak.clone();

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();
                let result = runtime.block_on(supabase.add_expense(
                    &token,
                    &group_id,
                    &description,
                    amount_cents,
                    &payer,
                    &member_ids,
                ));

                let _ = ui_weak.upgrade_in_event_loop(move |ui| match result {
                    Ok(_) => {
                        ui.set_expense_description("".into());
                        ui.set_expense_amount("".into());
                        ui.invoke_load_expenses();
                        ui.set_status(
                            format!(
                                "Expense saved: {} ({}), split equally.",
                                description,
                                money::format_cents(amount_cents)
                            )
                            .into(),
                        );
                    }
                    Err(error) => {
                        ui.set_status(format!("Could not save expense: {}", error).into());
                    }
                });
            });
        }
    });

    // LOAD THE EXPENSES OF THE OPEN GROUP
    ui.on_load_expenses({
        let supabase = supabase.clone();
        let groups = groups.clone();
        let access_token = access_token.clone();
        let selected_group = selected_group.clone();
        let ui_weak = ui.as_weak();

        move || {
            let Some(group_index) = *selected_group.borrow() else {
                return;
            };

            let group = match groups.lock().unwrap().get(group_index) {
                Some(group) => group.clone(),
                None => return,
            };

            let Some(token) = access_token.lock().unwrap().clone() else {
                return;
            };

            let supabase = supabase.clone();
            let ui_weak = ui_weak.clone();

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();
                let result = runtime.block_on(supabase.get_expenses(&token, &group.id));

                let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                    // Ignore a late answer if another group is open now.
                    if ui.get_selected_group_name().as_str() != group.name {
                        return;
                    }

                    match result {
                        Ok(expenses) => {
                            let items: Vec<ExpenseSummary> = expenses
                                .iter()
                                .map(|expense| ExpenseSummary {
                                    id: expense.id.clone().into(),
                                    description: expense.description.clone().into(),
                                    amount_text: format!(
                                        "₱{}",
                                        money::format_cents(expense.amount_cents)
                                    )
                                    .into(),
                                    paid_text: format!(
                                        "Paid by {} · {}",
                                        name_of(&group, &expense.paid_by),
                                        local_date(&expense.created_at)
                                    )
                                    .into(),
                                })
                                .collect();

                            ui.set_pending_delete_id("".into());
                            ui.set_expenses(ModelRc::new(VecModel::from(items)));
                        }
                        Err(error) => {
                            ui.set_status(format!("Could not load expenses: {}", error).into());
                        }
                    }
                });
            });
        }
    });

    // LOAD THE BALANCES OF THE OPEN GROUP (expenses and payments)
    ui.on_load_balances({
        let supabase = supabase.clone();
        let groups = groups.clone();
        let access_token = access_token.clone();
        let selected_group = selected_group.clone();
        let ui_weak = ui.as_weak();

        move || {
            let Some(group_index) = *selected_group.borrow() else {
                return;
            };

            let group = match groups.lock().unwrap().get(group_index) {
                Some(group) => group.clone(),
                None => return,
            };

            let Some(token) = access_token.lock().unwrap().clone() else {
                return;
            };

            let supabase = supabase.clone();
            let ui_weak = ui_weak.clone();

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();

                let result = runtime.block_on(async {
                    let expenses = supabase.get_expenses(&token, &group.id).await?;
                    let splits = supabase.get_group_splits(&token, &group.id).await?;
                    let settlements = supabase.get_settlements(&token, &group.id).await?;
                    Ok::<_, String>((expenses, splits, settlements))
                });

                let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                    // Ignore a late answer if another group is open now.
                    if ui.get_selected_group_name().as_str() != group.name {
                        return;
                    }

                    match result {
                        Ok((expenses, splits, settlements)) => {
                            let mut paid: Vec<(String, i64)> = expenses
                                .iter()
                                .map(|expense| (expense.paid_by.clone(), expense.amount_cents))
                                .collect();

                            let mut owed: Vec<(String, i64)> = splits
                                .iter()
                                .map(|split| (split.user_id.clone(), split.amount_cents))
                                .collect();

                            // A payment moves money from the payer to the receiver.
                            for settlement in &settlements {
                                paid.push((settlement.from_user.clone(), settlement.amount_cents));
                                owed.push((settlement.to_user.clone(), settlement.amount_cents));
                            }

                            let mut balances = money::compute_balances(&paid, &owed);

                            // Members who have no expenses yet are settled up.
                            for member_id in &group.member_ids {
                                balances.entry(member_id.clone()).or_insert(0);
                            }

                            // Biggest amount owed first, then by id.
                            let mut rows: Vec<(String, i64)> = balances.into_iter().collect();
                            rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));

                            let items: Vec<BalanceSummary> = rows
                                .into_iter()
                                .map(|(id, cents)| {
                                    let name = name_of(&group, &id);

                                    let (text, kind) = if cents > 0 {
                                        (
                                            format!(
                                                "{} is owed ₱{}",
                                                name,
                                                money::format_cents(cents)
                                            ),
                                            1,
                                        )
                                    } else if cents < 0 {
                                        (
                                            format!(
                                                "{} owes ₱{}",
                                                name,
                                                money::format_cents(-cents)
                                            ),
                                            -1,
                                        )
                                    } else {
                                        (format!("{} is settled up", name), 0)
                                    };

                                    BalanceSummary {
                                        text: text.into(),
                                        kind,
                                    }
                                })
                                .collect();

                            ui.set_balances(ModelRc::new(VecModel::from(items)));
                        }
                        Err(error) => {
                            ui.set_status(format!("Could not load balances: {}", error).into());
                        }
                    }
                });
            });
        }
    });

    // RECORD A PAYMENT (from the logged-in user to another member)
    ui.on_record_payment({
        let supabase = supabase.clone();
        let groups = groups.clone();
        let access_token = access_token.clone();
        let user_id = user_id.clone();
        let selected_group = selected_group.clone();
        let ui_weak = ui.as_weak();

        move |input_amount, recipient_choice| {
            let amount_cents = match money::parse_pesos_to_cents(&input_amount.to_string()) {
                Ok(cents) => cents,
                Err(message) => {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_status(message.into());
                    }
                    return;
                }
            };

            let Some(group_index) = *selected_group.borrow() else {
                return;
            };

            let (group_id, member_ids) = {
                let records = groups.lock().unwrap();

                let Some(group) = records.get(group_index) else {
                    return;
                };

                (group.id.clone(), group.member_ids.clone())
            };

            let token = access_token.lock().unwrap().clone();
            let me = user_id.lock().unwrap().clone();

            let (Some(token), Some(me)) = (token, me) else {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status("You are not logged in.".into());
                }
                return;
            };

            let recipient = if recipient_choice >= 0 {
                member_ids.get(recipient_choice as usize).cloned()
            } else {
                None
            };

            let Some(recipient) = recipient else {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status("Choose who you paid.".into());
                }
                return;
            };

            if recipient == me {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status("Choose someone other than yourself (tap the name).".into());
                }
                return;
            }

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status("Saving payment...".into());
            }

            let supabase = supabase.clone();
            let ui_weak = ui_weak.clone();

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();
                let result = runtime.block_on(supabase.add_settlement(
                    &token,
                    &group_id,
                    &me,
                    &recipient,
                    amount_cents,
                ));

                let _ = ui_weak.upgrade_in_event_loop(move |ui| match result {
                    Ok(()) => {
                        ui.set_settle_amount("".into());
                        ui.invoke_load_balances();
                        ui.set_status(
                            format!("Payment recorded: ₱{}.", money::format_cents(amount_cents))
                                .into(),
                        );
                    }
                    Err(error) => {
                        ui.set_status(format!("Could not save payment: {}", error).into());
                    }
                });
            });
        }
    });

    // DELETE AN EXPENSE
    ui.on_delete_expense({
        let supabase = supabase.clone();
        let access_token = access_token.clone();
        let ui_weak = ui.as_weak();

        move |expense_id| {
            let expense_id = expense_id.to_string();

            let Some(token) = access_token.lock().unwrap().clone() else {
                return;
            };

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status("Deleting expense...".into());
            }

            let supabase = supabase.clone();
            let ui_weak = ui_weak.clone();

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();
                let result = runtime.block_on(supabase.delete_expense(&token, &expense_id));

                let _ = ui_weak.upgrade_in_event_loop(move |ui| match result {
                    Ok(()) => {
                        ui.invoke_load_expenses();
                        ui.set_status("Expense deleted.".into());
                    }
                    Err(error) => {
                        ui.set_status(format!("Could not delete expense: {}", error).into());
                    }
                });
            });
        }
    });

    // REVOKE THE INVITE CODES OF THE OPEN GROUP
    ui.on_revoke_invites({
        let supabase = supabase.clone();
        let groups = groups.clone();
        let access_token = access_token.clone();
        let selected_group = selected_group.clone();
        let ui_weak = ui.as_weak();

        move || {
            let Some(group_index) = *selected_group.borrow() else {
                return;
            };

            let group_id = match groups.lock().unwrap().get(group_index) {
                Some(group) => group.id.clone(),
                None => return,
            };

            let Some(token) = access_token.lock().unwrap().clone() else {
                return;
            };

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status("Revoking invite codes...".into());
            }

            let supabase = supabase.clone();
            let ui_weak = ui_weak.clone();

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();
                let result = runtime.block_on(supabase.revoke_group_invites(&token, &group_id));

                let _ = ui_weak.upgrade_in_event_loop(move |ui| match result {
                    Ok(count) => {
                        ui.set_invite_code("".into());

                        if count == 0 {
                            ui.set_status("There were no active invite codes.".into());
                        } else {
                            ui.set_status(format!("{} invite code(s) revoked.", count).into());
                        }
                    }
                    Err(error) => {
                        ui.set_status(format!("Could not revoke invites: {}", error).into());
                    }
                });
            });
        }
    });

    // LEAVE THE OPEN GROUP
    ui.on_leave_group({
        let supabase = supabase.clone();
        let groups = groups.clone();
        let access_token = access_token.clone();
        let selected_group = selected_group.clone();
        let ui_weak = ui.as_weak();

        move || {
            let Some(group_index) = *selected_group.borrow() else {
                return;
            };

            let group_id = match groups.lock().unwrap().get(group_index) {
                Some(group) => group.id.clone(),
                None => return,
            };

            let Some(token) = access_token.lock().unwrap().clone() else {
                return;
            };

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status("Leaving group...".into());
            }

            let supabase = supabase.clone();
            let groups = groups.clone();
            let ui_weak = ui_weak.clone();

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();

                // Leave, then reload the group list and member counts.
                let result = runtime.block_on(async {
                    supabase.leave_group(&token, &group_id).await?;
                    let records = supabase.get_groups(&token).await?;
                    let counts = supabase.get_member_counts(&token).await?;
                    Ok::<_, String>((records, counts))
                });

                let _ = ui_weak.upgrade_in_event_loop(move |ui| match result {
                    Ok((records, counts)) => {
                        show_loaded_groups(&ui, &groups, records, &counts);
                        ui.invoke_close_group();
                        ui.set_status("You left the group.".into());
                    }
                    Err(error) => {
                        ui.set_status(format!("Could not leave group: {}", error).into());
                    }
                });
            });
        }
    });

    // LOG OUT (forgets the session on this computer and returns to the login screen)
    ui.on_logout({
        let groups = groups.clone();
        let access_token = access_token.clone();
        let refresh_token = refresh_token.clone();
        let user_id = user_id.clone();
        let selected_group = selected_group.clone();
        let group_model = group_model.clone();
        let member_model = member_model.clone();
        let ui_weak = ui.as_weak();

        move || {
            *access_token.lock().unwrap() = None;
            *refresh_token.lock().unwrap() = None;
            *user_id.lock().unwrap() = None;
            groups.lock().unwrap().clear();
            *selected_group.borrow_mut() = None;

            group_model.clear();
            member_model.clear();

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_expenses(ModelRc::default());
                ui.set_balances(ModelRc::default());
                ui.set_selected_group_name("".into());
                ui.set_invite_code("".into());
                ui.set_show_create_form(false);
                ui.set_show_join_form(false);
                ui.set_auth_password("".into());
                ui.set_confirm_password("".into());
                ui.set_is_authenticated(false);
                ui.set_auth_status("You have been logged out.".into());
                ui.set_status("Create your first group to get started.".into());
            }
        }
    });
}
