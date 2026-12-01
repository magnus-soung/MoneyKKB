mod auth;
mod supabase;

use slint::{ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

slint::include_modules!();

#[derive(Clone)]
struct Group {
    name: String,
    members: Vec<String>,
}

// Convert our Rust records into data that Slint can display.
fn build_group_summaries(groups: &[Group]) -> Vec<GroupSummary> {
    groups
        .iter()
        .map(|group| {
            let count = group.members.len();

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

    let ui = MainWindow::new()?;

    // Application data held in Rust.
    let groups = Rc::new(RefCell::new(Vec::<Group>::new()));

    let selected_group = Rc::new(RefCell::new(None::<usize>));

    // Models displayed by Slint.
    let group_model = Rc::new(VecModel::<GroupSummary>::from(Vec::<GroupSummary>::new()));

    let member_model = Rc::new(VecModel::<SharedString>::from(Vec::<SharedString>::new()));

    ui.set_groups(ModelRc::from(group_model.clone()));
    ui.set_current_members(ModelRc::from(member_model.clone()));

    ui.set_status("Prototype: group records are currently held in memory.".into());

    // CREATE GROUP
    ui.on_create_group({
        let groups = groups.clone();
        let selected_group = selected_group.clone();
        let group_model = group_model.clone();
        let member_model = member_model.clone();
        let ui_weak = ui.as_weak();

        move |input_name| {
            let name = input_name.to_string().trim().to_owned();

            if name.is_empty() {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status("Please enter a group name.".into());
                }
                return;
            }

            let mut records = groups.borrow_mut();

            // Prevent duplicate group names.
            if records
                .iter()
                .any(|group| group.name.eq_ignore_ascii_case(&name))
            {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status("A group with that name already exists.".into());
                }
                return;
            }

            // The creator is automatically the first member.
            records.push(Group {
                name: name.clone(),
                members: vec!["You".to_string()],
            });

            let new_index = records.len() - 1;

            group_model.set_vec(build_group_summaries(&records));

            member_model.set_vec(vec![SharedString::from("You")]);

            *selected_group.borrow_mut() = Some(new_index);

            drop(records);

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_selected_group_name(name.into());
                ui.set_show_create_form(false);
                ui.set_status("Group created successfully.".into());
            }
        }
    });

    // OPEN GROUP
    ui.on_open_group({
        let groups = groups.clone();
        let selected_group = selected_group.clone();
        let member_model = member_model.clone();
        let ui_weak = ui.as_weak();

        move |index| {
            if index < 0 {
                return;
            }

            let index = index as usize;

            let selected = groups.borrow().get(index).cloned();

            if let Some(group) = selected {
                *selected_group.borrow_mut() = Some(index);

                member_model.set_vec(
                    group
                        .members
                        .iter()
                        .cloned()
                        .map(SharedString::from)
                        .collect::<Vec<SharedString>>(),
                );

                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_selected_group_name(group.name.into());
                    ui.set_status("Group members loaded.".into());
                }
            }
        }
    });

    // ADD MEMBER
    ui.on_add_member({
        let groups = groups.clone();
        let selected_group = selected_group.clone();
        let member_model = member_model.clone();
        let group_model = group_model.clone();
        let ui_weak = ui.as_weak();

        move |input_name| {
            let name = input_name.to_string().trim().to_owned();

            if name.is_empty() {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status("Please enter a member name.".into());
                }
                return;
            }

            let Some(group_index) = *selected_group.borrow() else {
                return;
            };

            let mut records = groups.borrow_mut();

            if group_index >= records.len() {
                return;
            }

            // Prevent duplicate member names within a group.
            if records[group_index]
                .members
                .iter()
                .any(|member| member.eq_ignore_ascii_case(&name))
            {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_status("That member is already in this group.".into());
                }
                return;
            }

            records[group_index].members.push(name);

            let members = records[group_index]
                .members
                .iter()
                .cloned()
                .map(SharedString::from)
                .collect::<Vec<_>>();

            let summaries = build_group_summaries(&records);

            drop(records);

            member_model.set_vec(members);
            group_model.set_vec(summaries);

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status("Member added successfully.".into());
            }
        }
    });

    // REMOVE MEMBER
    ui.on_remove_member({
        let groups = groups.clone();
        let selected_group = selected_group.clone();
        let member_model = member_model.clone();
        let group_model = group_model.clone();
        let ui_weak = ui.as_weak();

        move |member_index| {
            // Never allow removal of the group creator.
            if member_index <= 0 {
                return;
            }

            let Some(group_index) = *selected_group.borrow() else {
                return;
            };

            let member_index = member_index as usize;

            let mut records = groups.borrow_mut();

            if group_index >= records.len() || member_index >= records[group_index].members.len() {
                return;
            }

            records[group_index].members.remove(member_index);

            let members = records[group_index]
                .members
                .iter()
                .cloned()
                .map(SharedString::from)
                .collect::<Vec<_>>();

            let summaries = build_group_summaries(&records);

            drop(records);

            member_model.set_vec(members);
            group_model.set_vec(summaries);

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status("Member removed successfully.".into());
            }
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
                ui.set_status("Select a group or create a new one.".into());
            }
        }
    });

    // USER LOGIN
    ui.on_login({
        let supabase = supabase.clone();
        let ui_weak = ui.as_weak();
        let access_token = access_token.clone();
        let refresh_token = refresh_token.clone();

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

            std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();

                let result = runtime.block_on(supabase.login(&email, &password));

                let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                    ui.set_auth_loading(false);

                    match result {
                        Ok(response) => {
                            if let Some(token) = response.access_token {
                                *access_token.lock().unwrap() = Some(token);
                                *refresh_token.lock().unwrap() = response.refresh_token;

                                ui.set_is_authenticated(true);
                                ui.set_auth_status("Login successful!".into());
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
