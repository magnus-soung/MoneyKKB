// Extra features built on top of the core app:
// the expense form (choose payer, split between chosen people or by exact amounts, edit),
// the activity list (expenses and payments), balances, payments (settle up),
// deleting expenses and payments, revoking invite codes, leaving a group and logging out.
// It also keeps the screen fresh (auto-refresh), keeps the session alive and remembers the login.

use crate::supabase::{
    CurrencyInfo, ExpenseInput, ExpenseRecord, FxInfo, GroupRecord, SplitRecord, Supabase,
};
use crate::{
    BalanceSummary, CurrencyOption, ExpenseSummary, Group, GroupSummary, MainWindow, SplitRow,
    build_group_summaries, money,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

// Exchange rates already fetched, so the rate service is not asked again for every tap.
type RateCache = Arc<Mutex<HashMap<String, (std::time::Instant, f64)>>>;

// The exchange rate for 1 `from` in `to`. Rates are kept for 10 minutes.
async fn cached_rate(
    supabase: &Supabase,
    cache: &RateCache,
    from: &str,
    to: &str,
) -> Result<f64, String> {
    let key = format!("{}>{}", from, to);

    let known = cache.lock().unwrap().get(&key).copied();
    if let Some((when, rate)) = known {
        if when.elapsed() < std::time::Duration::from_secs(600) {
            return Ok(rate);
        }
    }

    let rate = supabase.fetch_rate(from, to).await?;
    cache
        .lock()
        .unwrap()
        .insert(key, (std::time::Instant::now(), rate));
    Ok(rate)
}

// The currencies offered in the picker: (loaded, list). The list starts with a short built-in
// one and is replaced by the full list from the exchange-rate service once it has been downloaded.
type Catalogue = Arc<Mutex<(bool, Vec<CurrencyInfo>)>>;

fn fallback_currencies() -> Vec<CurrencyInfo> {
    [
        ("PHP", "Philippine Peso"),
        ("USD", "United States Dollar"),
        ("HKD", "Hong Kong Dollar"),
        ("EUR", "Euro"),
        ("GBP", "Pound Sterling"),
        ("JPY", "Japanese Yen"),
        ("CNY", "Chinese Renminbi Yuan"),
        ("SGD", "Singapore Dollar"),
        ("AUD", "Australian Dollar"),
        ("CAD", "Canadian Dollar"),
        ("KRW", "South Korean Won"),
        ("TWD", "New Taiwan Dollar"),
        ("THB", "Thai Baht"),
        ("MYR", "Malaysian Ringgit"),
        ("IDR", "Indonesian Rupiah"),
        ("VND", "Vietnamese Dong"),
        ("INR", "Indian Rupee"),
        ("AED", "United Arab Emirates Dirham"),
        ("SAR", "Saudi Riyal"),
        ("CHF", "Swiss Franc"),
        ("NZD", "New Zealand Dollar"),
    ]
    .iter()
    .map(|(code, name)| CurrencyInfo {
        code: code.to_string(),
        name: name.to_string(),
    })
    .collect()
}

// The rows shown in the currency picker for what was typed in the search box.
// target 2 = "convert to": the currency being converted from is left out, and a
// "keep as it is" row comes first.
fn picker_options(
    catalogue: &Catalogue,
    filter: &str,
    target: i32,
    entered: &str,
) -> Vec<CurrencyOption> {
    let needle = filter.trim().to_lowercase();
    let all = catalogue.lock().unwrap().1.clone();

    let mut matches: Vec<CurrencyInfo> = all
        .into_iter()
        .filter(|currency| !(target == 2 && currency.code == entered))
        .filter(|currency| {
            needle.is_empty()
                || currency.code.to_lowercase().contains(&needle)
                || currency.name.to_lowercase().contains(&needle)
        })
        .collect();

    // PHP, USD and HKD first, then everything else from A to Z.
    matches.sort_by_key(|currency| {
        (
            money::CURRENCIES
                .iter()
                .position(|known| *known == currency.code.as_str())
                .unwrap_or(usize::MAX),
            currency.code.clone(),
        )
    });

    let mut options: Vec<CurrencyOption> = Vec::new();

    if target == 2 && needle.is_empty() {
        options.push(CurrencyOption {
            code: "".into(),
            name: format!("Keep as {} (no conversion)", entered).into(),
        });
    }

    options.extend(matches.into_iter().map(|currency| CurrencyOption {
        code: currency.code.into(),
        name: currency.name.into(),
    }));

    options
}

// Fills the picker list in the window from the search box and the catalogue.
fn refresh_picker(ui: &MainWindow, catalogue: &Catalogue) {
    let options = picker_options(
        catalogue,
        ui.get_currency_filter().as_str(),
        ui.get_picker_target(),
        ui.get_expense_currency().as_str(),
    );

    ui.set_currency_options(ModelRc::new(VecModel::from(options)));
}

// Downloads the full currency list in the background (silently keeps the built-in list on failure).
fn load_catalogue(supabase: &Supabase, catalogue: &Catalogue, ui_weak: &slint::Weak<MainWindow>) {
    let supabase = supabase.clone();
    let catalogue = catalogue.clone();
    let ui_weak = ui_weak.clone();

    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().unwrap();

        if let Ok(list) = runtime.block_on(supabase.fetch_currencies()) {
            if !list.is_empty() {
                *catalogue.lock().unwrap() = (true, list);

                let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                    if ui.get_picker_target() != 0 {
                        refresh_picker(&ui, &catalogue);
                    }
                });
            }
        }
    });
}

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

// One row per group member for the "split between" part of the expense form.
// With `existing` (when editing) the people who share the expense are ticked and
// their amounts are filled in; without it everybody is ticked.
fn split_rows_for(group: &Group, existing: Option<&[SplitRecord]>, digits: u32) -> Vec<SplitRow> {
    group
        .member_ids
        .iter()
        .map(|member_id| {
            let share = existing.and_then(|splits| splits.iter().find(|s| s.user_id == *member_id));

            let selected = match existing {
                Some(_) => share.is_some(),
                None => true,
            };

            let amount = share
                .map(|s| money::format_amount(s.amount_cents, digits))
                .unwrap_or_default();

            SplitRow {
                name: name_of(group, member_id).into(),
                selected,
                amount: amount.into(),
            }
        })
        .collect()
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

// ---- Saved session ("remember login") ------------------------------------------------------
// Only the refresh token is saved, in ~/.config/moneykkb/session, readable by your user only.

fn session_path() -> Option<PathBuf> {
    crate::supabase::config_dir().map(|dir| dir.join("moneykkb").join("session"))
}

#[cfg(unix)]
fn write_private(path: &Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(contents.as_bytes())?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn write_private(path: &Path, contents: &str) -> std::io::Result<()> {
    std::fs::write(path, contents)
}

// Saves the refresh token so the next start can log in without a password.
pub(crate) fn save_session(refresh_token: &str) {
    let Some(path) = session_path() else {
        return;
    };

    if let Some(folder) = path.parent() {
        if std::fs::create_dir_all(folder).is_err() {
            return;
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700));
        }
    }

    let _ = write_private(&path, refresh_token);
}

fn load_session() -> Option<String> {
    let text = std::fs::read_to_string(session_path()?).ok()?;
    let token = text.trim().to_string();

    if token.is_empty() { None } else { Some(token) }
}

fn clear_session() {
    if let Some(path) = session_path() {
        let _ = std::fs::remove_file(path);
    }
}

// True when the server rejected the saved session (as opposed to a network problem).
fn session_rejected(error: &str) -> bool {
    error.starts_with("HTTP 400") || error.starts_with("HTTP 401") || error.starts_with("HTTP 403")
}

pub(crate) fn install(ui: &MainWindow, shared: Shared) -> Vec<slint::Timer> {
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

    // The expenses and splits of the open group, kept so "Edit" can fill the form.
    let last_expenses: Arc<Mutex<Vec<ExpenseRecord>>> = Arc::new(Mutex::new(Vec::new()));
    let last_splits: Arc<Mutex<Vec<SplitRecord>>> = Arc::new(Mutex::new(Vec::new()));
    let rate_cache: RateCache = Arc::new(Mutex::new(HashMap::new()));
    let catalogue: Catalogue = Arc::new(Mutex::new((false, fallback_currencies())));

    // OPEN THE EXPENSE FORM FOR A NEW EXPENSE
    ui.on_new_expense({
        let groups = groups.clone();
        let selected_group = selected_group.clone();
        let ui_weak = ui.as_weak();

        move || {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };

            let Some(group_index) = *selected_group.borrow() else {
                return;
            };

            let group = match groups.lock().unwrap().get(group_index) {
                Some(group) => group.clone(),
                None => return,
            };

            if group.member_ids.is_empty() {
                ui.set_status("Members are still loading. Try again in a moment.".into());
                return;
            }

            ui.set_split_rows(ModelRc::new(VecModel::from(split_rows_for(
                &group, None, 2,
            ))));
            ui.set_expense_description("".into());
            ui.set_expense_amount("".into());
            ui.set_payer_index(-1);
            ui.set_split_mode(0);
            ui.set_expense_currency("PHP".into());
            ui.set_convert_to("".into());
            ui.set_fx_preview("".into());
            ui.set_editing_expense_id("".into());
            ui.set_show_expense_form(true);
        }
    });

    // OPEN THE EXPENSE FORM FILLED IN WITH AN EXISTING EXPENSE
    ui.on_edit_expense({
        let groups = groups.clone();
        let selected_group = selected_group.clone();
        let last_expenses = last_expenses.clone();
        let last_splits = last_splits.clone();
        let ui_weak = ui.as_weak();

        move |expense_id| {
            let expense_id = expense_id.to_string();

            let Some(ui) = ui_weak.upgrade() else {
                return;
            };

            let Some(group_index) = *selected_group.borrow() else {
                return;
            };

            let group = match groups.lock().unwrap().get(group_index) {
                Some(group) => group.clone(),
                None => return,
            };

            let expense = last_expenses
                .lock()
                .unwrap()
                .iter()
                .find(|expense| expense.id == expense_id)
                .cloned();

            let Some(expense) = expense else {
                ui.set_status("Could not find that expense. Reload the list and try again.".into());
                return;
            };

            let splits: Vec<SplitRecord> = last_splits
                .lock()
                .unwrap()
                .iter()
                .filter(|split| split.expense_id == expense_id)
                .cloned()
                .collect();

            // Shares that differ by at most one centavo came from an equal split.
            let equal = match (
                splits.iter().map(|s| s.amount_cents).min(),
                splits.iter().map(|s| s.amount_cents).max(),
            ) {
                (Some(min), Some(max)) => max - min <= 1,
                _ => true,
            };

            let payer_position = group
                .member_ids
                .iter()
                .position(|id| *id == expense.paid_by)
                .map(|position| position as i32);

            if payer_position.is_none() {
                ui.set_status(
                    "The original payer is no longer in the group. Choose who paid.".into(),
                );
            }

            ui.set_split_rows(ModelRc::new(VecModel::from(split_rows_for(
                &group,
                Some(&splits),
                money::minor_digits(&expense.currency),
            ))));
            ui.set_expense_description(expense.description.clone().into());
            ui.set_expense_amount(
                money::format_amount(expense.amount_cents, money::minor_digits(&expense.currency))
                    .into(),
            );
            ui.set_payer_index(payer_position.unwrap_or(-1));
            ui.set_split_mode(if equal { 0 } else { 1 });
            ui.set_expense_currency(expense.currency.clone().into());
            ui.set_convert_to("".into());
            ui.set_fx_preview("".into());
            if expense.original_currency.is_some() {
                ui.set_status(
                    "This expense was converted. Saving keeps the converted amount and drops the original-amount note."
                        .into(),
                );
            }
            ui.set_editing_expense_id(expense_id.into());
            ui.set_show_expense_form(true);
        }
    });

    // CLOSE THE EXPENSE FORM WITHOUT SAVING
    ui.on_cancel_expense_form({
        let ui_weak = ui.as_weak();

        move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_show_expense_form(false);
                ui.set_editing_expense_id("".into());
            }
        }
    });

    // TICK OR UNTICK A PERSON IN THE SPLIT
    ui.on_toggle_split({
        let ui_weak = ui.as_weak();

        move |index| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };

            let rows = ui.get_split_rows();
            let index = index as usize;

            if let Some(mut row) = rows.row_data(index) {
                row.selected = !row.selected;
                rows.set_row_data(index, row);
            }
        }
    });

    // REMEMBER WHAT WAS TYPED IN A PERSON'S EXACT AMOUNT
    ui.on_set_split_amount({
        let ui_weak = ui.as_weak();

        move |index, text| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };

            let rows = ui.get_split_rows();
            let index = index as usize;

            if let Some(mut row) = rows.row_data(index) {
                row.amount = text;
                rows.set_row_data(index, row);
            }
        }
    });

    // OPEN THE CURRENCY PICKER (1 = amount currency, 2 = convert to, 3 = payment currency)
    ui.on_open_currency_picker({
        let supabase = supabase.clone();
        let catalogue = catalogue.clone();
        let ui_weak = ui.as_weak();

        move |target| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };

            ui.set_currency_filter("".into());
            ui.set_picker_target(target);
            refresh_picker(&ui, &catalogue);

            // If the full list has not been downloaded yet, try again now.
            let loaded = catalogue.lock().unwrap().0;
            if !loaded {
                load_catalogue(&supabase, &catalogue, &ui_weak);
            }
        }
    });

    // NARROW THE CURRENCY LIST TO WHAT WAS TYPED
    ui.on_filter_currencies({
        let catalogue = catalogue.clone();
        let ui_weak = ui.as_weak();

        move |text| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };

            ui.set_currency_filter(text);
            refresh_picker(&ui, &catalogue);
        }
    });

    // A CURRENCY WAS TAPPED IN THE LIST
    ui.on_pick_currency({
        let ui_weak = ui.as_weak();

        move |code| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };

            match ui.get_picker_target() {
                1 => {
                    ui.set_expense_currency(code);
                    ui.set_convert_to("".into());
                    ui.set_fx_preview("".into());
                }
                2 => {
                    ui.set_convert_to(code);
                    ui.invoke_fetch_fx_preview();
                }
                3 => {
                    ui.set_settle_currency(code);
                }
                _ => {}
            }

            ui.set_picker_target(0);
        }
    });

    // SHOW THE EXCHANGE RATE FOR THE CHOSEN CONVERSION
    ui.on_fetch_fx_preview({
        let supabase = supabase.clone();
        let rate_cache = rate_cache.clone();
        let ui_weak = ui.as_weak();

        move || {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };

            let from = ui.get_expense_currency().to_string();
            let to = ui.get_convert_to().to_string();

            if to.is_empty() || from == to {
                ui.set_fx_preview("".into());
                return;
            }

            ui.set_fx_preview("Getting the exchange rate...".into());

            let supabase = supabase.clone();
            let rate_cache = rate_cache.clone();
            let ui_weak = ui_weak.clone();

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();
                let result = runtime.block_on(cached_rate(&supabase, &rate_cache, &from, &to));

                let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                    // Ignore a late answer if the choice changed meanwhile.
                    if ui.get_expense_currency().as_str() != from
                        || ui.get_convert_to().as_str() != to
                    {
                        return;
                    }

                    match result {
                        Ok(rate) => ui.set_fx_preview(
                            format!(
                                "1 {} = {:.4} {} (reference rate, saved with the expense)",
                                from, rate, to
                            )
                            .into(),
                        ),
                        Err(error) => ui.set_fx_preview(
                            format!("Could not get the exchange rate: {}", error).into(),
                        ),
                    }
                });
            });
        }
    });

    // SAVE AN EXPENSE (new or edited), optionally converted to another currency
    ui.on_add_expense({
        let supabase = supabase.clone();
        let groups = groups.clone();
        let access_token = access_token.clone();
        let user_id = user_id.clone();
        let selected_group = selected_group.clone();
        let rate_cache = rate_cache.clone();
        let ui_weak = ui.as_weak();

        move |input_description, input_amount, payer_choice| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };

            let description = input_description.to_string().trim().to_string();

            if description.is_empty() || description.chars().count() > 100 {
                ui.set_status("The description must be 1 to 100 characters.".into());
                return;
            }

            // The currency the amount was typed in, and the one to convert it to (if any).
            let entered_currency = ui.get_expense_currency().to_string();

            if !money::is_currency_code(&entered_currency) {
                ui.set_status("Choose a currency for the amount.".into());
                return;
            }

            let entered_digits = money::minor_digits(&entered_currency);

            let amount_cents = match money::parse_amount(&input_amount.to_string(), entered_digits)
            {
                Ok(cents) => cents,
                Err(message) => {
                    ui.set_status(message.into());
                    return;
                }
            };

            let convert_to = ui.get_convert_to().to_string();
            let convert_target: Option<String> =
                if convert_to.is_empty() || convert_to == entered_currency {
                    None
                } else {
                    Some(convert_to)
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
                ui.set_status("Members are still loading. Try again in a moment.".into());
                return;
            }

            // Who shares the expense, and (in exact mode) how much each person pays.
            let rows = ui.get_split_rows();
            let exact = ui.get_split_mode() == 1;

            let mut split_users: Vec<String> = Vec::new();
            let mut split_amounts: Vec<i64> = Vec::new();

            for index in 0..rows.row_count() {
                let Some(row) = rows.row_data(index) else {
                    continue;
                };

                if !row.selected {
                    continue;
                }

                let Some(member_id) = member_ids.get(index) else {
                    continue;
                };

                split_users.push(member_id.clone());

                if exact {
                    match money::parse_amount(row.amount.as_str(), entered_digits) {
                        Ok(cents) => split_amounts.push(cents),
                        Err(_) => {
                            ui.set_status(
                                format!(
                                    "Enter an amount for {} (or untick them).",
                                    row.name.as_str()
                                )
                                .into(),
                            );
                            return;
                        }
                    }
                }
            }

            if split_users.is_empty() {
                ui.set_status("Choose at least one person to split with.".into());
                return;
            }

            let amounts: Option<Vec<i64>> = if exact {
                let total: i64 = split_amounts.iter().sum();

                if total != amount_cents {
                    ui.set_status(
                        format!(
                            "The shares add up to {} but the total is {}.",
                            money::format_money(total, &entered_currency),
                            money::format_money(amount_cents, &entered_currency)
                        )
                        .into(),
                    );
                    return;
                }

                Some(split_amounts)
            } else {
                None
            };

            let editing = ui.get_editing_expense_id().to_string();
            let editing_id: Option<String> = if editing.is_empty() {
                None
            } else {
                Some(editing)
            };

            let token = access_token.lock().unwrap().clone();
            let me = user_id.lock().unwrap().clone();

            // -1 means "me"; any other number is a position in the member list.
            let payer = if payer_choice >= 0 {
                member_ids.get(payer_choice as usize).cloned()
            } else {
                me
            };

            let (Some(token), Some(payer)) = (token, payer) else {
                ui.set_status("You are not logged in, or the payer is unknown.".into());
                return;
            };

            let working_message = if convert_target.is_some() {
                "Getting the exchange rate and saving..."
            } else {
                "Saving expense..."
            };
            ui.set_status(working_message.into());

            let supabase = supabase.clone();
            let rate_cache = rate_cache.clone();
            let ui_weak = ui_weak.clone();

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();

                let result = runtime.block_on(async {
                    let mut stored_currency = entered_currency.clone();
                    let mut stored_amount = amount_cents;
                    let mut stored_shares = amounts.clone();
                    let mut fx: Option<FxInfo> = None;

                    // Converting: fetch the rate once and convert the total and every share with it.
                    if let Some(target) = &convert_target {
                        let rate =
                            cached_rate(&supabase, &rate_cache, &entered_currency, target).await?;

                        let target_digits = money::minor_digits(target);

                        stored_amount = money::convert_minor(
                            amount_cents,
                            rate,
                            entered_digits,
                            target_digits,
                        )?;

                        stored_shares = match &amounts {
                            Some(shares) => Some(money::convert_shares_minor(
                                shares,
                                rate,
                                stored_amount,
                                entered_digits,
                                target_digits,
                            )?),
                            None => None,
                        };

                        stored_currency = target.clone();

                        fx = Some(FxInfo {
                            original_amount_cents: amount_cents,
                            original_currency: entered_currency.clone(),
                            rate,
                        });
                    }

                    let note = match &fx {
                        Some(info) => format!(
                            ", converted from {} at {:.4}",
                            money::format_money(
                                info.original_amount_cents,
                                &info.original_currency
                            ),
                            info.rate
                        ),
                        None => String::new(),
                    };

                    let input = ExpenseInput {
                        expense_id: editing_id,
                        group_id,
                        description: description.clone(),
                        amount_cents: stored_amount,
                        currency: stored_currency.clone(),
                        paid_by: payer,
                        split_users,
                        split_amounts: stored_shares,
                        fx,
                    };

                    supabase.save_expense(&token, &input).await?;

                    Ok::<_, String>(format!(
                        "Expense saved: {} ({}{}).",
                        description,
                        money::format_money(stored_amount, &stored_currency),
                        note
                    ))
                });

                let _ = ui_weak.upgrade_in_event_loop(move |ui| match result {
                    Ok(message) => {
                        ui.set_expense_description("".into());
                        ui.set_expense_amount("".into());
                        ui.set_editing_expense_id("".into());
                        ui.set_show_expense_form(false);
                        ui.invoke_load_expenses();
                        ui.set_status(message.into());
                    }
                    Err(error) => {
                        ui.set_status(format!("Could not save expense: {}", error).into());
                    }
                });
            });
        }
    });

    // LOAD THE ACTIVITY (EXPENSES AND PAYMENTS) OF THE OPEN GROUP
    ui.on_load_expenses({
        let supabase = supabase.clone();
        let groups = groups.clone();
        let access_token = access_token.clone();
        let selected_group = selected_group.clone();
        let last_expenses = last_expenses.clone();
        let last_splits = last_splits.clone();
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
            let last_expenses = last_expenses.clone();
            let last_splits = last_splits.clone();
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
                            // Newest first; payments and expenses are mixed by date.
                            let mut rows: Vec<(String, ExpenseSummary)> = Vec::new();

                            for expense in &expenses {
                                rows.push((
                                    expense.created_at.clone(),
                                    ExpenseSummary {
                                        id: expense.id.clone().into(),
                                        kind: 0,
                                        description: expense.description.clone().into(),
                                        amount_text: money::format_money(
                                            expense.amount_cents,
                                            &expense.currency,
                                        )
                                        .into(),
                                        paid_text: format!(
                                            "Paid by {} · {}{}",
                                            name_of(&group, &expense.paid_by),
                                            local_date(&expense.created_at),
                                            match (
                                                &expense.original_currency,
                                                expense.original_amount_cents,
                                                expense.fx_rate,
                                            ) {
                                                (Some(currency), Some(cents), Some(rate)) =>
                                                    format!(
                                                        " · from {} at {:.4}",
                                                        money::format_money(cents, currency),
                                                        rate
                                                    ),
                                                _ => String::new(),
                                            }
                                        )
                                        .into(),
                                    },
                                ));
                            }

                            for payment in &settlements {
                                rows.push((
                                    payment.created_at.clone(),
                                    ExpenseSummary {
                                        id: payment.id.clone().into(),
                                        kind: 1,
                                        description: format!(
                                            "{} paid {}",
                                            name_of(&group, &payment.from_user),
                                            name_of(&group, &payment.to_user)
                                        )
                                        .into(),
                                        amount_text: money::format_money(
                                            payment.amount_cents,
                                            &payment.currency,
                                        )
                                        .into(),
                                        paid_text: format!(
                                            "Payment · {}",
                                            local_date(&payment.created_at)
                                        )
                                        .into(),
                                    },
                                ));
                            }

                            rows.sort_by(|a, b| b.0.cmp(&a.0));
                            let items: Vec<ExpenseSummary> =
                                rows.into_iter().map(|(_, item)| item).collect();

                            *last_expenses.lock().unwrap() = expenses;
                            *last_splits.lock().unwrap() = splits;

                            ui.set_pending_delete_id("".into());
                            ui.set_expenses(ModelRc::new(VecModel::from(items)));
                        }
                        Err(error) => {
                            ui.set_status(format!("Could not load activity: {}", error).into());
                        }
                    }
                });
            });
        }
    });

    // LOAD THE BALANCES OF THE OPEN GROUP (one set of balances per currency)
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
                            // Which currency each expense is in.
                            let currency_of: HashMap<String, String> = expenses
                                .iter()
                                .map(|expense| (expense.id.clone(), expense.currency.clone()))
                                .collect();

                            // Per currency: what each person paid and what each person owes.
                            let mut per_currency: HashMap<
                                String,
                                (Vec<(String, i64)>, Vec<(String, i64)>),
                            > = HashMap::new();

                            for expense in &expenses {
                                per_currency
                                    .entry(expense.currency.clone())
                                    .or_default()
                                    .0
                                    .push((expense.paid_by.clone(), expense.amount_cents));
                            }

                            for split in &splits {
                                if let Some(currency) = currency_of.get(&split.expense_id) {
                                    per_currency
                                        .entry(currency.clone())
                                        .or_default()
                                        .1
                                        .push((split.user_id.clone(), split.amount_cents));
                                }
                            }

                            // A payment moves money from the payer to the receiver.
                            for payment in &settlements {
                                let entry =
                                    per_currency.entry(payment.currency.clone()).or_default();
                                entry
                                    .0
                                    .push((payment.from_user.clone(), payment.amount_cents));
                                entry
                                    .1
                                    .push((payment.to_user.clone(), payment.amount_cents));
                            }

                            // Currencies in a fixed order (PHP, USD, HKD), then any others.
                            let mut currencies: Vec<String> =
                                per_currency.keys().cloned().collect();
                            currencies.sort_by_key(|currency| {
                                (
                                    money::CURRENCIES
                                        .iter()
                                        .position(|known| *known == currency.as_str())
                                        .unwrap_or(usize::MAX),
                                    currency.clone(),
                                )
                            });

                            let mut items: Vec<BalanceSummary> = Vec::new();
                            let mut with_balance: HashSet<String> = HashSet::new();

                            for currency in &currencies {
                                let (paid, owed) = &per_currency[currency];
                                let balances = money::compute_balances(paid, owed);

                                // Biggest amount owed first, then by id.
                                let mut rows: Vec<(String, i64)> = balances
                                    .into_iter()
                                    .filter(|(_, cents)| *cents != 0)
                                    .collect();
                                rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));

                                for (id, cents) in rows {
                                    with_balance.insert(id.clone());
                                    let name = name_of(&group, &id);

                                    let (text, kind) = if cents > 0 {
                                        (
                                            format!(
                                                "{} is owed {}",
                                                name,
                                                money::format_money(cents, currency)
                                            ),
                                            1,
                                        )
                                    } else {
                                        (
                                            format!(
                                                "{} owes {}",
                                                name,
                                                money::format_money(-cents, currency)
                                            ),
                                            -1,
                                        )
                                    };

                                    items.push(BalanceSummary {
                                        text: text.into(),
                                        kind,
                                    });
                                }
                            }

                            // Members with nothing to pay or receive in any currency.
                            for member_id in &group.member_ids {
                                if !with_balance.contains(member_id) {
                                    items.push(BalanceSummary {
                                        text: format!(
                                            "{} is settled up",
                                            name_of(&group, member_id)
                                        )
                                        .into(),
                                        kind: 0,
                                    });
                                }
                            }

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
            let currency = match ui_weak.upgrade() {
                Some(ui) => ui.get_settle_currency().to_string(),
                None => return,
            };

            if !money::is_currency_code(&currency) {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status("Choose a currency for the payment.".into());
                }
                return;
            }

            let amount_cents = match money::parse_amount(
                &input_amount.to_string(),
                money::minor_digits(&currency),
            ) {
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
                    &currency,
                ));

                let _ = ui_weak.upgrade_in_event_loop(move |ui| match result {
                    Ok(()) => {
                        ui.set_settle_amount("".into());
                        ui.invoke_load_balances();
                        ui.set_status(
                            format!(
                                "Payment recorded: {}.",
                                money::format_money(amount_cents, &currency)
                            )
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

    // DELETE A PAYMENT
    ui.on_delete_payment({
        let supabase = supabase.clone();
        let access_token = access_token.clone();
        let ui_weak = ui.as_weak();

        move |payment_id| {
            let payment_id = payment_id.to_string();

            let Some(token) = access_token.lock().unwrap().clone() else {
                return;
            };

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status("Deleting payment...".into());
            }

            let supabase = supabase.clone();
            let ui_weak = ui_weak.clone();

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();
                let result = runtime.block_on(supabase.delete_settlement(&token, &payment_id));

                let _ = ui_weak.upgrade_in_event_loop(move |ui| match result {
                    Ok(()) => {
                        ui.invoke_load_expenses();
                        ui.set_status("Payment deleted.".into());
                    }
                    Err(error) => {
                        ui.set_status(format!("Could not delete payment: {}", error).into());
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
            clear_session();
            groups.lock().unwrap().clear();
            *selected_group.borrow_mut() = None;

            group_model.clear();
            member_model.clear();

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_expenses(ModelRc::default());
                ui.set_balances(ModelRc::default());
                ui.set_split_rows(ModelRc::default());
                ui.set_fx_preview("".into());
                ui.set_picker_target(0);
                ui.set_show_expense_form(false);
                ui.set_editing_expense_id("".into());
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

    // Download the full currency list in the background.
    load_catalogue(&supabase, &catalogue, &ui.as_weak());

    let mut timers: Vec<slint::Timer> = Vec::new();

    // AUTO-REFRESH: reload what is on screen every 30 seconds
    let refresh_timer = slint::Timer::default();
    refresh_timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_secs(30),
        {
            let supabase = supabase.clone();
            let groups = groups.clone();
            let access_token = access_token.clone();
            let ui_weak = ui.as_weak();

            move || {
                let Some(ui) = ui_weak.upgrade() else {
                    return;
                };

                if !ui.get_is_authenticated() {
                    return;
                }

                if ui.get_selected_group_name().is_empty() {
                    // Group list screen: reload the groups and their member counts.
                    let Some(token) = access_token.lock().unwrap().clone() else {
                        return;
                    };

                    let supabase = supabase.clone();
                    let groups = groups.clone();
                    let ui_weak = ui_weak.clone();

                    std::thread::spawn(move || {
                        let runtime = tokio::runtime::Runtime::new().unwrap();

                        let result = runtime.block_on(async {
                            let records = supabase.get_groups(&token).await?;
                            let counts = supabase.get_member_counts(&token).await?;
                            Ok::<_, String>((records, counts))
                        });

                        let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                            // A group may have been opened meanwhile; errors are ignored quietly.
                            if !ui.get_selected_group_name().is_empty() {
                                return;
                            }

                            if let Ok((records, counts)) = result {
                                show_loaded_groups(&ui, &groups, records, &counts);
                            }
                        });
                    });
                } else if ui.get_details_tab() == 1 && !ui.get_show_expense_form() {
                    ui.invoke_load_expenses();
                } else if ui.get_details_tab() == 2 {
                    ui.invoke_load_balances();
                }
            }
        },
    );
    timers.push(refresh_timer);

    // KEEP THE SESSION ALIVE: get a fresh access token every 30 minutes
    let token_timer = slint::Timer::default();
    token_timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_secs(30 * 60),
        {
            let supabase = supabase.clone();
            let access_token = access_token.clone();
            let refresh_token = refresh_token.clone();
            let ui_weak = ui.as_weak();

            move || {
                let Some(saved) = refresh_token.lock().unwrap().clone() else {
                    return;
                };

                let supabase = supabase.clone();
                let access_token = access_token.clone();
                let refresh_token = refresh_token.clone();
                let ui_weak = ui_weak.clone();

                std::thread::spawn(move || {
                    let runtime = tokio::runtime::Runtime::new().unwrap();
                    let result = runtime.block_on(supabase.refresh_session(&saved));

                    let _ = ui_weak.upgrade_in_event_loop(move |ui| match result {
                        Ok(session) => {
                            if let Some(token) = session.access_token {
                                *access_token.lock().unwrap() = Some(token);
                            }

                            if let Some(new_refresh) = session.refresh_token {
                                save_session(&new_refresh);
                                *refresh_token.lock().unwrap() = Some(new_refresh);
                            }
                        }
                        Err(error) => {
                            // Only a rejected session logs you out; a network problem is retried later.
                            if session_rejected(&error) {
                                ui.invoke_logout();
                                ui.set_auth_status(
                                    "Your session expired. Please log in again.".into(),
                                );
                            }
                        }
                    });
                });
            }
        },
    );
    timers.push(token_timer);

    // RESTORE THE SAVED SESSION (log in without a password when the app starts)
    if let Some(saved) = load_session() {
        ui.set_auth_loading(true);
        ui.set_auth_status("Restoring your session...".into());

        let supabase = supabase.clone();
        let groups = groups.clone();
        let access_token = access_token.clone();
        let refresh_token = refresh_token.clone();
        let user_id = user_id.clone();
        let ui_weak = ui.as_weak();

        std::thread::spawn(move || {
            let runtime = tokio::runtime::Runtime::new().unwrap();

            let result = runtime.block_on(async {
                let session = supabase.refresh_session(&saved).await?;

                let token = session
                    .access_token
                    .clone()
                    .ok_or_else(|| "HTTP 401: the session has no access token".to_string())?;

                let records = supabase.get_groups(&token).await?;
                let counts = supabase.get_member_counts(&token).await?;
                Ok::<_, String>((session, records, counts))
            });

            let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                ui.set_auth_loading(false);

                match result {
                    Ok((session, records, counts)) => {
                        *access_token.lock().unwrap() = session.access_token;

                        if let Some(new_refresh) = session.refresh_token {
                            save_session(&new_refresh);
                            *refresh_token.lock().unwrap() = Some(new_refresh);
                        }

                        *user_id.lock().unwrap() = session.user.map(|user| user.id);

                        show_loaded_groups(&ui, &groups, records, &counts);
                        ui.set_is_authenticated(true);
                        ui.set_auth_status("".into());
                        ui.set_status("Groups loaded.".into());
                    }
                    Err(error) => {
                        if session_rejected(&error) {
                            clear_session();
                            ui.set_auth_status("Your saved session expired. Please log in.".into());
                        } else {
                            ui.set_auth_status(
                                format!(
                                    "Could not restore your session ({}). Please log in.",
                                    error
                                )
                                .into(),
                            );
                        }
                    }
                }
            });
        });
    }

    timers
}
