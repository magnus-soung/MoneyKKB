mod auth;
mod extras;
mod money;
mod supabase;

use slint::Model;
use slint::{ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

slint::include_modules!();

#[derive(Clone)]
struct Group {
    id: String,
    name: String,
    members: Vec<String>,
    member_ids: Vec<String>,
    member_count: usize,
}

// Convert our Rust records into data that Slint can display.
fn build_group_summaries(groups: &[Group]) -> Vec<GroupSummary> {
    groups
        .iter()
        .map(|group| {
            let count = group.member_count;

            let summary = if count == 1 {
                "1 member".to_string()
            } else {
                format!("{count} members")
            };

            GroupSummary {
                name: group.name.clone().into(),
                member_summary_text: summary.into(),
            }
        })
        .collect()
}

fn main() -> Result<(), slint::PlatformError> {
    let supabase = match supabase::Supabase::new() {
        Ok(client) => {
            println!("Supabase configuration loaded successfully!");
            client
        }
        Err(error) => {
            eprintln!("Supabase configuration error: {}", error);
            return Ok(());
        }
    };

    let supabase_test = supabase.clone();

    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().expect("Failed to create Tokio runtime");

        match runtime.block_on(supabase_test.test_connection()) {
            Ok(()) => println!("Successfully connected to Supabase!"),
            Err(error) => eprintln!("Supabase connection error: {}", error),
        }
    });

    // Store the authenticated user's session tokens in memory.
    let access_token = Arc::new(Mutex::new(None::<String>));
    let refresh_token = Arc::new(Mutex::new(None::<String>));
    let user_id = Arc::new(Mutex::new(None::<String>));

    let ui = MainWindow::new()?;

    // Application data held in Rust.
    let groups = Arc::new(Mutex::new(Vec::<Group>::new()));

    let selected_group = Rc::new(RefCell::new(None::<usize>));

    // Models displayed by Slint.
    let group_model = Rc::new(VecModel::<GroupSummary>::from(Vec::<GroupSummary>::new()));

    let member_model = Rc::new(VecModel::<SharedString>::from(Vec::<SharedString>::new()));

    ui.set_groups(ModelRc::from(group_model.clone()));
    ui.set_current_members(ModelRc::from(member_model.clone()));

    ui.set_status("Prototype: group records are currently held in memory.".into());

    // CREATE GROUP
    ui.on_create_group({
        let supabase = supabase.clone();
        let groups = groups.clone();
        let access_token = access_token.clone();
        let user_id = user_id.clone();
        let ui_weak = ui.as_weak();

        move |input_name| {
            let name = input_name.to_string().trim().to_owned();

            if name.is_empty() {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status("Please enter a group name.".into());
                }
                return;
            }

            // Prevent duplicate group names.
            let duplicate = groups
                .lock()
                .unwrap()
                .iter()
                .any(|group| group.name.eq_ignore_ascii_case(&name));

            if duplicate {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status("A group with that name already exists.".into());
                }
                return;
            }

            // We need the real session token and the real Supabase user ID.
            let token = access_token.lock().unwrap().clone();
            let owner_id = user_id.lock().unwrap().clone();

            let (Some(token), Some(owner_id)) = (token, owner_id) else {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status("You are not logged in.".into());
                }
                return;
            };

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status("Saving group...".into());
            }

            let supabase = supabase.clone();
            let groups = groups.clone();
            let ui_weak = ui_weak.clone();

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();
                let result = runtime.block_on(supabase.create_group(&token, &owner_id, &name));

                let _ = ui_weak.upgrade_in_event_loop(move |ui| match result {
                    Ok(record) => {
                        let mut records = groups.lock().unwrap();

                        // Newest first, same order as when groups are loaded.
                        records.insert(
                            0,
                            Group {
                                id: record.id,
                                name: record.name,
                                members: Vec::new(), // members load in a later step
                                member_ids: Vec::new(),
                                member_count: 1,
                            },
                        );

                        let summaries = build_group_summaries(&records);
                        drop(records);

                        let model = ui.get_groups();
                        if let Some(vec_model) =
                            model.as_any().downcast_ref::<VecModel<GroupSummary>>()
                        {
                            vec_model.set_vec(summaries);
                        }

                        ui.set_show_create_form(false);
                        ui.set_status("Group created and saved.".into());
                    }
                    Err(error) => {
                        ui.set_status(format!("Could not save group: {}", error).into());
                    }
                });
            });
        }
    });

    // OPEN GROUP
    ui.on_open_group({
        let supabase = supabase.clone();
        let groups = groups.clone();
        let access_token = access_token.clone();
        let selected_group = selected_group.clone();
        let member_model = member_model.clone();
        let ui_weak = ui.as_weak();

        move |index| {
            if index < 0 {
                return;
            }

            let index = index as usize;

            let selected = groups.lock().unwrap().get(index).cloned();

            let Some(group) = selected else {
                return;
            };

            let Some(token) = access_token.lock().unwrap().clone() else {
                return;
            };

            *selected_group.borrow_mut() = Some(index);
            member_model.clear();

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_selected_group_name(group.name.clone().into());
                ui.set_invite_code("".into());
                ui.set_details_tab(0);
                ui.set_payer_index(-1);
                ui.set_recipient_index(0);
                ui.set_settle_amount("".into());
                ui.set_pending_delete_id("".into());
                ui.set_leave_pending(false);
                ui.set_show_expense_form(false);
                ui.set_expenses(ModelRc::default());
                ui.set_balances(ModelRc::default());
                ui.set_status("Loading members...".into());
            }

            let group_id = group.id.clone();
            let group_name = group.name.clone();

            let supabase = supabase.clone();
            let groups = groups.clone();
            let ui_weak = ui_weak.clone();

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();
                let result = runtime.block_on(supabase.get_group_members(&token, &group_id));

                let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                    // Ignore a late answer if another group was opened or this one was closed.
                    if ui.get_selected_group_name().as_str() != group_name {
                        return;
                    }

                    match result {
                        Ok(members) => {
                            let names: Vec<String> = members
                                .iter()
                                .map(|member| format!("{} ({})", member.display_name, member.role))
                                .collect();

                            let ids: Vec<String> = members
                                .iter()
                                .map(|member| member.user_id.clone())
                                .collect();

                            // Remember the members so the group list shows the right count.
                            let summaries = {
                                let mut records = groups.lock().unwrap();

                                if let Some(record) =
                                    records.iter_mut().find(|record| record.id == group_id)
                                {
                                    record.members = names.clone();
                                    record.member_ids = ids;
                                    record.member_count = names.len();
                                }

                                build_group_summaries(&records)
                            };

                            let members_model = ui.get_current_members();
                            if let Some(vec_model) = members_model
                                .as_any()
                                .downcast_ref::<VecModel<SharedString>>()
                            {
                                vec_model.set_vec(
                                    names
                                        .iter()
                                        .cloned()
                                        .map(SharedString::from)
                                        .collect::<Vec<SharedString>>(),
                                );
                            }

                            let groups_model = ui.get_groups();
                            if let Some(vec_model) = groups_model
                                .as_any()
                                .downcast_ref::<VecModel<GroupSummary>>()
                            {
                                vec_model.set_vec(summaries);
                            }

                            ui.set_status("Group members loaded.".into());
                        }
                        Err(error) => {
                            ui.set_status(format!("Could not load members: {}", error).into());
                        }
                    }
                });
            });
        }
    });

    // CREATE INVITE CODE
    ui.on_create_invite({
        let supabase = supabase.clone();
        let groups = groups.clone();
        let access_token = access_token.clone();
        let selected_group = selected_group.clone();
        let ui_weak = ui.as_weak();

        move || {
            let Some(index) = *selected_group.borrow() else {
                return;
            };

            let group_id = match groups.lock().unwrap().get(index) {
                Some(group) => group.id.clone(),
                None => return,
            };

            let Some(token) = access_token.lock().unwrap().clone() else {
                return;
            };

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status("Creating invite code...".into());
            }

            let supabase = supabase.clone();
            let ui_weak = ui_weak.clone();

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();
                let result = runtime.block_on(supabase.create_group_invite(&token, &group_id));

                let _ = ui_weak.upgrade_in_event_loop(move |ui| match result {
                    Ok(code) => {
                        ui.set_invite_code(code.into());
                        ui.set_status("Invite code created. It works for 7 days.".into());
                    }
                    Err(error) => {
                        ui.set_status(format!("Could not create invite: {}", error).into());
                    }
                });
            });
        }
    });

    // JOIN A GROUP WITH AN INVITE CODE
    ui.on_join_group({
        let supabase = supabase.clone();
        let groups = groups.clone();
        let access_token = access_token.clone();
        let ui_weak = ui.as_weak();

        move |input_code| {
            let code = input_code.to_string().trim().to_lowercase();

            if code.is_empty() {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status("Please enter an invite code.".into());
                }
                return;
            }

            let Some(token) = access_token.lock().unwrap().clone() else {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status("You are not logged in.".into());
                }
                return;
            };

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status("Joining group...".into());
            }

            let supabase = supabase.clone();
            let groups = groups.clone();
            let ui_weak = ui_weak.clone();

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();

                // Join, then reload the group list and member counts.
                let result = runtime.block_on(async {
                    supabase.join_group_with_code(&token, &code).await?;
                    let records = supabase.get_groups(&token).await?;
                    let counts = supabase.get_member_counts(&token).await?;
                    Ok::<_, String>((records, counts))
                });

                let _ = ui_weak.upgrade_in_event_loop(move |ui| match result {
                    Ok((records, counts)) => {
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
                        if let Some(vec_model) =
                            model.as_any().downcast_ref::<VecModel<GroupSummary>>()
                        {
                            vec_model.set_vec(summaries);
                        }

                        ui.set_show_join_form(false);
                        ui.set_status("Joined group.".into());
                    }
                    Err(error) => {
                        ui.set_status(format!("Could not join group: {}", error).into());
                    }
                });
            });
        }
    });

    // EXTRA FEATURES (payments, delete expense, revoke invites, leave group, log out,
    // and the expense and balance lists) live in src/extras.rs
    let _timers = extras::install(
        &ui,
        extras::Shared {
            supabase: supabase.clone(),
            groups: groups.clone(),
            access_token: access_token.clone(),
            refresh_token: refresh_token.clone(),
            user_id: user_id.clone(),
            selected_group: selected_group.clone(),
            group_model: group_model.clone(),
            member_model: member_model.clone(),
        },
    );

    // REMOVE MEMBER
    ui.on_remove_member({
        let supabase = supabase.clone();
        let groups = groups.clone();
        let access_token = access_token.clone();
        let selected_group = selected_group.clone();
        let ui_weak = ui.as_weak();

        move |member_index| {
            // The first row is the group creator and can never be removed.
            if member_index <= 0 {
                return;
            }

            let member_index = member_index as usize;

            let Some(group_index) = *selected_group.borrow() else {
                return;
            };

            let (group_id, group_name, member_id) = {
                let records = groups.lock().unwrap();

                let Some(group) = records.get(group_index) else {
                    return;
                };
                let Some(member_id) = group.member_ids.get(member_index) else {
                    return;
                };

                (group.id.clone(), group.name.clone(), member_id.clone())
            };

            let Some(token) = access_token.lock().unwrap().clone() else {
                return;
            };

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status("Removing member...".into());
            }

            let supabase = supabase.clone();
            let groups = groups.clone();
            let ui_weak = ui_weak.clone();

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();
                let result =
                    runtime.block_on(supabase.remove_group_member(&token, &group_id, &member_id));

                let _ = ui_weak.upgrade_in_event_loop(move |ui| match result {
                    Ok(()) => {
                        let (names, summaries) = {
                            let mut records = groups.lock().unwrap();

                            if let Some(group) = records.iter_mut().find(|g| g.id == group_id) {
                                if let Some(position) =
                                    group.member_ids.iter().position(|id| *id == member_id)
                                {
                                    group.member_ids.remove(position);
                                    if position < group.members.len() {
                                        group.members.remove(position);
                                    }
                                }
                                group.member_count = group.members.len();
                            }

                            let names = records
                                .iter()
                                .find(|g| g.id == group_id)
                                .map(|g| g.members.clone())
                                .unwrap_or_default();

                            (names, build_group_summaries(&records))
                        };

                        // Only refresh the member list if this group is still open.
                        if ui.get_selected_group_name().as_str() == group_name {
                            let members_model = ui.get_current_members();
                            if let Some(vec_model) = members_model
                                .as_any()
                                .downcast_ref::<VecModel<SharedString>>()
                            {
                                vec_model.set_vec(
                                    names
                                        .iter()
                                        .cloned()
                                        .map(SharedString::from)
                                        .collect::<Vec<SharedString>>(),
                                );
                            }
                        }

                        let groups_model = ui.get_groups();
                        if let Some(vec_model) = groups_model
                            .as_any()
                            .downcast_ref::<VecModel<GroupSummary>>()
                        {
                            vec_model.set_vec(summaries);
                        }

                        ui.set_status("Member removed.".into());
                    }
                    Err(error) => {
                        ui.set_status(format!("Could not remove member: {}", error).into());
                    }
                });
            });
        }
    });

    // CLOSE GROUP DETAILS
    ui.on_close_group({
        let selected_group = selected_group.clone();
        let member_model = member_model.clone();
        let ui_weak = ui.as_weak();

        move || {
            *selected_group.borrow_mut() = None;

            member_model.clear();

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_selected_group_name("".into());
                ui.set_invite_code("".into());
                ui.set_status("Select a group or create a new one.".into());
            }
        }
    });

    // USER LOGIN
    ui.on_login({
        let groups = groups.clone();
        let supabase = supabase.clone();
        let ui_weak = ui.as_weak();
        let access_token = access_token.clone();
        let refresh_token = refresh_token.clone();
        let user_id = user_id.clone();

        move |email, password| {
            let email = email.to_string();
            let password = password.to_string();

            if email.trim().is_empty() || password.is_empty() {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_auth_status("Enter your email and password.".into());
                }
                return;
            }

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_auth_loading(true);
                ui.set_auth_status("Signing in...".into());
            }

            let supabase = supabase.clone();
            let ui_weak = ui_weak.clone();
            let access_token = access_token.clone();
            let refresh_token = refresh_token.clone();
            let user_id = user_id.clone();
            let groups = groups.clone();

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();

                let result = runtime.block_on(supabase.login(&email, &password));

                let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                    ui.set_auth_loading(false);

                    match result {
                        Ok(response) => {
                            if let Some(token) = response.access_token {
                                let token_for_groups = token.clone();

                                *access_token.lock().unwrap() = Some(token);
                                *refresh_token.lock().unwrap() = response.refresh_token;
                                *user_id.lock().unwrap() = response.user.map(|user| user.id);

                                ui.set_is_authenticated(true);
                                ui.set_auth_status("Login successful!".into());
                                if let Some(saved) = refresh_token.lock().unwrap().clone() {
                                    extras::save_session(&saved);
                                }
                                ui.set_status("Loading your groups...".into());

                                // Load this user's groups from Supabase on a background thread.
                                let supabase = supabase.clone();
                                let groups = groups.clone();
                                let ui_weak = ui.as_weak();

                                std::thread::spawn(move || {
                                    let runtime = tokio::runtime::Runtime::new().unwrap();
                                    let result = runtime.block_on(async {
                                        let records =
                                            supabase.get_groups(&token_for_groups).await?;
                                        let counts =
                                            supabase.get_member_counts(&token_for_groups).await?;
                                        Ok::<_, String>((records, counts))
                                    });

                                    let _ = ui_weak.upgrade_in_event_loop(move |ui| match result {
                                        Ok((records, counts)) => {
                                            let loaded: Vec<Group> = records
                                                .into_iter()
                                                .map(|record| {
                                                    let member_count = counts
                                                        .get(&record.id)
                                                        .copied()
                                                        .unwrap_or(0);
                                                    Group {
                                                        id: record.id,
                                                        name: record.name,
                                                        members: Vec::new(), // names load when a group is opened
                                                        member_ids: Vec::new(),
                                                        member_count,
                                                    }
                                                })
                                                .collect();

                                            let summaries = build_group_summaries(&loaded);
                                            *groups.lock().unwrap() = loaded;

                                            let model = ui.get_groups();
                                            if let Some(vec_model) = model
                                                .as_any()
                                                .downcast_ref::<VecModel<GroupSummary>>()
                                            {
                                                vec_model.set_vec(summaries);
                                            }

                                            ui.set_status("Groups loaded.".into());
                                        }
                                        Err(error) => {
                                            ui.set_status(
                                                format!("Could not load groups: {}", error).into(),
                                            );
                                        }
                                    });
                                });
                            } else {
                                ui.set_auth_status(
                                    "Please verify your email before logging in.".into(),
                                );
                            }
                        }
                        Err(error) => {
                            ui.set_auth_status(format!("Login failed: {}", error).into());
                        }
                    }
                });
            });
        }
    });

    // USER REGISTRATION
    ui.on_register({
        let supabase = supabase.clone();
        let ui_weak = ui.as_weak();
        let access_token = access_token.clone();
        let refresh_token = refresh_token.clone();

        move |email, password| {
            let email = email.to_string();
            let password = password.to_string();

            if email.trim().is_empty() || password.len() < 6 {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_auth_status(
                        "Enter a valid email and password (at least 6 characters).".into()
                    );
                }
                return;
            }

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_auth_loading(true);
                ui.set_auth_status("Creating your account...".into());
            }

            let supabase = supabase.clone();
            let ui_weak = ui_weak.clone();
            let access_token = access_token.clone();
            let refresh_token = refresh_token.clone();

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();

                let result = runtime.block_on(
                    supabase.register(&email, &password)
                );

                let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                    ui.set_auth_loading(false);

                    match result {
                        Ok(response) => {
                            if let Some(token) = response.access_token {
                                *access_token.lock().unwrap() = Some(token);
                                *refresh_token.lock().unwrap() = response.refresh_token;

                                ui.set_is_authenticated(true);
                                ui.set_auth_status("Account created successfully!".into());
                            } else {
                                ui.set_show_register(false);
                                ui.set_auth_password("".into());
                                ui.set_confirm_password("".into());
                                ui.set_auth_status(
                                    "Account created! Please check your email to verify your account.".into()
                                );
                            }
                        }
                        Err(error) => {
                            ui.set_auth_status(
                                format!("Registration failed: {}", error).into()
                            );
                        }
                    }
                });
            });
        }
    });

    ui.run()
}
