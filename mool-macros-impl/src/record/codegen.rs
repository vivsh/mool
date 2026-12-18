use quote::quote;
use std::collections::HashSet;
use syn::{DeriveInput, Type};

use crate::record_types::{
    is_flatten, is_json, is_reference, is_selectable, is_skip, option_inner_type,
};
use crate::record_types::{
    is_insertable, is_option, is_primary_key, is_updateable, is_write_candidate,
};
use crate::schemable::{FieldMeta, ParsedStruct, to_snake_case};
use crate::typed_handles::gen_typed_handles;

/// Derives the Record trait for deserializing database rows into structs.
pub fn derive_record(
    input: proc_macro2::TokenStream,
    runtime_path: proc_macro2::TokenStream,
) -> proc_macro2::TokenStream {
    let input = match syn::parse2::<DeriveInput>(input) {
        Ok(input) => input,
        Err(err) => return err.to_compile_error(),
    };
    derive_record_impl(&input, runtime_path, &[])
}

/// Derives physical-column serialization for one migration-managed record.
pub fn derive_managed_record(
    input: proc_macro2::TokenStream,
    runtime_path: proc_macro2::TokenStream,
) -> proc_macro2::TokenStream {
    let input = match syn::parse2::<DeriveInput>(input) {
        Ok(input) => input,
        Err(err) => return err.to_compile_error(),
    };
    let parsed = match ParsedStruct::from_derive_input(input.clone()) {
        Ok(parsed) => parsed,
        Err(error) => return error.to_compile_error(),
    };
    let crate_path = crate::runtime_path(&input, runtime_path);
    gen_managed_record_impl(&parsed, &crate_path)
}

/// Internal implementation of Record derive macro.
pub(crate) fn derive_record_impl(
    input: &DeriveInput,
    runtime_path: proc_macro2::TokenStream,
    model_primary_keys: &[String],
) -> proc_macro2::TokenStream {
    let parsed = match ParsedStruct::from_derive_input(input.clone()) {
        Ok(p) => p,
        Err(e) => return e.to_compile_error(),
    };

    let ident = &parsed.ident;
    let mut generics = parsed.generics.clone();

    let crate_path = crate::runtime_path(input, runtime_path);

    gen_where_clause(&mut generics, &parsed.fields, &crate_path);

    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    let table_name = gen_table_name(&parsed, &crate_path);
    let table_schema = gen_table_schema(&parsed, &crate_path);
    let scan_root = gen_scan_root(&parsed.fields);
    let references = gen_references(&parsed.fields, &crate_path);
    let laterals = match gen_laterals(&parsed, &crate_path) {
        Ok(fields) => fields,
        Err(err) => return err.to_compile_error(),
    };
    let has_prefetch = parsed.fields.iter().any(|f| f.column.prefetch.is_some());
    let direct = !laterals.is_empty();
    let nested: Vec<_> = parsed
        .fields
        .iter()
        .filter(|f| is_selectable(f) && !is_skip(f) && (is_flatten(f) || is_reference(f)))
        .map(|f| option_inner_type(&f.ty).unwrap_or(&f.ty))
        .collect();
    let field_inits = gen_field_initializers(&parsed.fields, &crate_path);
    let field_inits_unordered = gen_field_initializers_unordered(&parsed.fields, &crate_path);
    let column_names = gen_record_column_names(&parsed.fields, &crate_path);
    let insert_names = gen_write_column_names(&parsed.fields, &crate_path, BindMode::Insert, &[]);
    let update_names = gen_write_column_names(
        &parsed.fields,
        &crate_path,
        BindMode::Update,
        model_primary_keys,
    );
    let insert_stmts = gen_bind_statements(&parsed.fields, &crate_path, BindMode::Insert, &[]);
    let update_stmts = gen_bind_statements(
        &parsed.fields,
        &crate_path,
        BindMode::Update,
        model_primary_keys,
    );
    let insert_arms = gen_bind_selected_arms(&parsed.fields, &crate_path, BindMode::Insert, &[]);
    let update_arms = gen_bind_selected_arms(
        &parsed.fields,
        &crate_path,
        BindMode::Update,
        model_primary_keys,
    );
    let (batch_column_type, batch_column_values) = gen_batch_columns(&parsed.fields, &crate_path);
    let typed_handles = gen_typed_handles(&parsed, &crate_path);

    quote! {
        impl #impl_generics #crate_path::Record for #ident #ty_generics #where_clause {
            const HAS_PREFETCH: bool = #has_prefetch #(|| <#nested as #crate_path::Record>::HAS_PREFETCH)*;
            const LATERAL_DEPTH: u8 = if false #(|| <#nested as #crate_path::Record>::LATERAL_DEPTH != 0)* { 2 } else { #direct as u8 };
            fn record_schema() -> #crate_path::RecordSchema<Self> {
                let references = {
                    let mut refs = ::std::vec::Vec::new();
                    #(#references)*
                    refs
                };
                let columns = {
                    let mut cols = ::std::vec::Vec::new();
                    #(#column_names)*
                    cols
                };
                let insert_columns = {
                    let mut cols = ::std::vec::Vec::new();
                    #(#insert_names)*
                    cols
                };
                let update_columns = {
                    let mut cols = ::std::vec::Vec::new();
                    #(#update_names)*
                    cols
                };
                #crate_path::RecordSchema::new(#table_name)
                    .schema(#table_schema)
                    .root(#scan_root)
                    .references(references)
                    #(#laterals)*
                    .columns(columns)
                    .insert_columns(insert_columns)
                    .update_columns(update_columns)
            }

            fn record_bind_insert_values(
                &self,
                args: &mut #crate_path::backend::Arguments<'static>,
            ) -> Result<(), #crate_path::sqlx::Error> {
                #(#insert_stmts)*
                Ok(())
            }

            fn record_bind_insert_selected(
                &self,
                columns: &[&str],
                args: &mut #crate_path::backend::Arguments<'static>,
            ) -> Result<(), #crate_path::sqlx::Error> {
                for column in columns {
                    match *column {
                        #(#insert_arms)*
                        other => {
                            return Err(#crate_path::sqlx::Error::ColumnNotFound(other.to_string()));
                        }
                    }
                }
                Ok(())
            }

            fn record_bind_update_values(
                &self,
                args: &mut #crate_path::backend::Arguments<'static>,
            ) -> Result<(), #crate_path::sqlx::Error> {
                #(#update_stmts)*
                Ok(())
            }

            fn record_bind_update_selected(
                &self,
                columns: &[&str],
                args: &mut #crate_path::backend::Arguments<'static>,
            ) -> Result<(), #crate_path::sqlx::Error> {
                for column in columns {
                    match *column {
                        #(#update_arms)*
                        other => {
                            return Err(#crate_path::sqlx::Error::ColumnNotFound(other.to_string()));
                        }
                    }
                }
                Ok(())
            }

            fn record_scan_ordered(
                row: &#crate_path::backend::Row,
                start_idx: &mut usize,
            ) -> Result<Self, #crate_path::sqlx::Error> {
                use #crate_path::sqlx::Row as _;
                use #crate_path::sqlx::ValueRef as _;
                Ok(Self {
                    #(#field_inits)*
                })
            }

            fn record_scan_unordered(
                row: &#crate_path::backend::Row,
            ) -> Result<Self, #crate_path::sqlx::Error> {
                use #crate_path::sqlx::Row as _;
                Ok(Self {
                    #(#field_inits_unordered)*
                })
            }
        }

        impl #impl_generics #crate_path::BatchRecord for #ident #ty_generics #where_clause {
            type BatchColumns = #batch_column_type;

            fn batch_columns(
                rows: &[Self],
            ) -> Result<Self::BatchColumns, #crate_path::sqlx::Error> {
                Ok(#batch_column_values)
            }
        }

        impl #impl_generics #crate_path::sqlx::FromRow<'_, #crate_path::backend::Row> for #ident #ty_generics #where_clause {
            fn from_row(row: &#crate_path::backend::Row) -> Result<Self, #crate_path::sqlx::Error> {
                <Self as #crate_path::Record>::record_scan(row)
            }
        }

        #typed_handles
    }
}

/// Generates type-checked provider adapters without executing application code.
fn gen_laterals(
    parsed: &ParsedStruct,
    path: &proc_macro2::TokenStream,
) -> syn::Result<Vec<proc_macro2::TokenStream>> {
    let mut definitions = Vec::new();
    for f in &parsed.fields {
        let Some(provider) = &f.column.lateral else {
            continue;
        };
        let roots: Vec<_> = parsed
            .fields
            .iter()
            .filter(|f| is_flatten(f) && is_selectable(f) && !is_skip(f))
            .collect();
        if roots.len() != 1 || parsed.fields.iter().any(|f| f.column.prefetch.is_some()) {
            return Err(syn::Error::new_spanned(
                &f.ty,
                "lateral requires exactly one flattened model root and cannot be mixed with prefetch",
            ));
        }
        let root = &roots[0].ty;
        let provider = &provider.path;
        let ty = option_inner_type(&f.ty).unwrap_or(&f.ty);
        let name = f
            .ident
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default();
        let join = if is_option(&f.ty) {
            quote!(Left)
        } else {
            quote!(Inner)
        };
        definitions.push(quote! {
            .lateral(#name, #path::JoinType::#join, |table, binding| {
                let parent = #path::queries::ModelTable::<#root>::lateral_root(table, binding)?;
                let body: #path::queries::Subquery<#ty> = #provider(&parent);
                body.lateral_body()
            })
        });
    }
    Ok(definitions)
}

/// Generates physical-column serialization for migration-managed records.
fn gen_managed_record_impl(
    parsed: &ParsedStruct,
    crate_path: &proc_macro2::TokenStream,
) -> proc_macro2::TokenStream {
    let ident = &parsed.ident;
    let mut generics = parsed.generics.clone();
    let where_clause = generics.make_where_clause();
    let statements = managed_value_statements(&parsed.fields, crate_path, where_clause);
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();

    quote! {
        impl #impl_generics #crate_path::ManagedRecord for #ident #ty_generics #where_clause {
            fn managed_values(
                &self,
            ) -> Result<
                ::std::collections::BTreeMap<::std::string::String, #crate_path::ManagedValue>,
                #crate_path::ManagedRecordError,
            > {
                let mut values = ::std::collections::BTreeMap::new();
                #(#statements)*
                Ok(values)
            }
        }
    }
}

/// Builds managed-row collection statements and serialization bounds.
fn managed_value_statements(
    fields: &[FieldMeta],
    crate_path: &proc_macro2::TokenStream,
    where_clause: &mut syn::WhereClause,
) -> Vec<proc_macro2::TokenStream> {
    fields
        .iter()
        .filter(|field| is_insertable(field))
        .filter_map(|field| managed_value_statement(field, crate_path, where_clause))
        .collect()
}

/// Serializes one insertable record field by physical database column name.
fn managed_value_statement(
    field: &FieldMeta,
    crate_path: &proc_macro2::TokenStream,
    where_clause: &mut syn::WhereClause,
) -> Option<proc_macro2::TokenStream> {
    let ident = field.ident.as_ref()?;
    if is_flatten(field) {
        let ty = &field.ty;
        where_clause.predicates.push(syn::parse_quote! {
            #ty: #crate_path::ManagedRecord
        });
        return Some(quote! {
            for (column, value) in #crate_path::ManagedRecord::managed_values(&self.#ident)? {
                if values.insert(column.clone(), value).is_some() {
                    return Err(#crate_path::ManagedRecordError::DuplicateColumn { column });
                }
            }
        });
    }

    let ty = &field.ty;
    where_clause.predicates.push(syn::parse_quote! {
        #ty: #crate_path::serde::Serialize
    });
    let column = field
        .column
        .name
        .as_ref()
        .map(|name| name.value())
        .or_else(|| field.ident.as_ref().map(ToString::to_string))?;
    let json_document = match (is_json(field), is_option(ty)) {
        (true, true) => quote! { self.#ident.is_some() },
        (true, false) => quote! { true },
        (false, _) => quote! { false },
    };
    Some(quote! {
        {
            let column = #column.to_string();
            let value = #crate_path::__private::managed_row_value(&self.#ident, &column, #json_document)?;
            if values.insert(column.clone(), value).is_some() {
                return Err(#crate_path::ManagedRecordError::DuplicateColumn { column });
            }
        }
    })
}

/// Generate where clause predicates for Record trait bounds.
fn gen_where_clause(
    generics: &mut syn::Generics,
    fields: &[FieldMeta],
    crate_path: &proc_macro2::TokenStream,
) {
    let mut seen = HashSet::new();
    let wc = generics.where_clause.get_or_insert(syn::WhereClause {
        where_token: <syn::Token![where]>::default(),
        predicates: syn::punctuated::Punctuated::new(),
    });

    for field in fields {
        if is_skip(field) {
            continue;
        }

        let ty = &field.ty;
        let ty_str = quote::quote!(#ty).to_string();

        if is_flatten(field) && is_selectable(field) {
            let bound_ty = option_inner_type(ty).unwrap_or(ty);
            let bound_ty_str = quote::quote!(#bound_ty).to_string();
            if seen.insert(bound_ty_str) {
                wc.predicates.push(syn::parse_quote! {
                    #bound_ty: #crate_path::BatchRecord
                });
            }
        } else if is_reference(field) && is_selectable(field) {
            let bound_ty = option_inner_type(ty).unwrap_or(ty);
            let bound_ty_str = quote::quote!(#bound_ty).to_string();
            if seen.insert(bound_ty_str) {
                wc.predicates.push(syn::parse_quote! {
                    #bound_ty: #crate_path::Record
                });
            }
        } else if is_json(field) && is_selectable(field) && seen.insert(ty_str.clone()) {
            wc.predicates.push(syn::parse_quote! {
                #ty: ::serde::de::DeserializeOwned
            });
        }

        if !is_insertable(field) && !is_updateable(field, &[]) {
            continue;
        }

        if is_flatten(field) {
            if seen.insert(ty_str.clone()) {
                wc.predicates.push(syn::parse_quote! {
                    #ty: #crate_path::Record
                });
            }
        } else if is_json(field) {
            if seen.insert(format!("{ty_str}:serialize")) {
                wc.predicates.push(syn::parse_quote! {
                    #ty: ::serde::Serialize
                });
            }
        } else {
            wc.predicates.push(syn::parse_quote! {
                #ty: ::core::clone::Clone
                    + for<'q> #crate_path::sqlx::Encode<'q, #crate_path::backend::Database>
                    + #crate_path::sqlx::Type<#crate_path::backend::Database>
                    + ::core::marker::Send
            });
        }
    }
}

fn gen_batch_columns(
    fields: &[FieldMeta],
    crate_path: &proc_macro2::TokenStream,
) -> (proc_macro2::TokenStream, proc_macro2::TokenStream) {
    let mut types = Vec::new();
    let mut values = Vec::new();
    for field in fields.iter().filter(|field| is_insertable(field)) {
        let Some(ident) = field.ident.as_ref() else {
            continue;
        };
        let ty = &field.ty;
        if is_flatten(field) {
            types.push(quote! { <#ty as #crate_path::BatchRecord>::BatchColumns });
            values.push(quote! {
                {
                    let nested = rows
                        .iter()
                        .map(|row| row.#ident.clone())
                        .collect::<::std::vec::Vec<_>>();
                    <#ty as #crate_path::BatchRecord>::batch_columns(&nested)?
                }
            });
        } else if is_json(field) {
            let (storage, encode) = gen_json_encode(field, quote! { row.#ident }, crate_path);
            types.push(quote! { ::std::vec::Vec<#storage> });
            values.push(quote! {
                rows.iter().map(|row| #encode)
                    .collect::<Result<::std::vec::Vec<_>, _>>()?
            });
        } else {
            types.push(quote! { ::std::vec::Vec<#ty> });
            values.push(quote! {
                rows.iter()
                    .map(|row| row.#ident.clone())
                    .collect::<::std::vec::Vec<_>>()
            });
        }
    }
    (quote! { (#(#types,)*) }, quote! { (#(#values,)*) })
}

/// Generate field initializers for struct construction.
fn gen_field_initializers(
    fields: &[FieldMeta],
    crate_path: &proc_macro2::TokenStream,
) -> Vec<proc_macro2::TokenStream> {
    let mut inits = Vec::with_capacity(fields.len());

    for field in fields {
        let Some(ident) = &field.ident else {
            continue;
        };

        let init = if is_skip(field) || !is_selectable(field) {
            gen_default_init(ident)
        } else if field.column.lateral.is_some() && is_option(&field.ty) {
            let inner = option_inner_type(&field.ty).unwrap_or(&field.ty);
            quote! { #ident: {
                let absent = row.try_get_raw(*start_idx)?.is_null();
                *start_idx += 1;
                if absent {
                    *start_idx += <#inner as #crate_path::Record>::record_column_names().len();
                    None
                } else {
                    Some(<#inner as #crate_path::Record>::record_scan_ordered(row, start_idx)?)
                }
            }, }
        } else if is_reference(field) && is_option(&field.ty) {
            gen_optional_reference_init(ident, &field.ty, crate_path)
        } else if is_flatten(field) || is_reference(field) {
            gen_flatten_init(
                ident,
                option_inner_type(&field.ty).unwrap_or(&field.ty),
                crate_path,
            )
        } else if is_json(field) {
            gen_json_init(ident, field, crate_path)
        } else {
            gen_scalar_init(ident)
        };

        inits.push(init);
    }

    inits
}

fn gen_table_name(
    parsed: &ParsedStruct,
    crate_path: &proc_macro2::TokenStream,
) -> proc_macro2::TokenStream {
    if let Some(name) = parsed
        .container
        .name
        .as_ref()
        .or(parsed.container.table.as_ref())
    {
        let value = name.value();
        return quote! { #value };
    }

    if let Some(root) = parsed.fields.iter().find(|f| is_flatten(f))
        && parsed.fields.iter().any(|f| f.column.lateral.is_some())
    {
        let ty = &root.ty;
        return quote! { <#ty as #crate_path::Record>::record_table_name() };
    }
    if let Some(field) = parsed
        .fields
        .iter()
        .find(|field| is_flatten(field) || (is_reference(field) && field.column.lateral.is_none()))
    {
        let ty = option_inner_type(&field.ty).unwrap_or(&field.ty);
        return quote! { <#ty as #crate_path::Record>::record_table_name() };
    }

    let value = to_snake_case(&parsed.ident.to_string());
    quote! { #value }
}

fn gen_table_schema(
    parsed: &ParsedStruct,
    path: &proc_macro2::TokenStream,
) -> proc_macro2::TokenStream {
    if let Some(schema) = parsed.container.schema.as_ref() {
        let value = schema.value();
        quote! { Some(#value) }
    } else if parsed.fields.iter().any(|f| f.column.lateral.is_some())
        && let Some(root) = parsed.fields.iter().find(|f| is_flatten(f))
    {
        let ty = &root.ty;
        quote! { <#ty as #path::Record>::record_table_schema() }
    } else {
        quote! { None }
    }
}

fn gen_scan_root(fields: &[FieldMeta]) -> proc_macro2::TokenStream {
    if fields.iter().any(|f| f.column.lateral.is_some())
        && let Some(root) = fields
            .iter()
            .find(|f| is_flatten(f))
            .and_then(|f| f.ident.as_ref())
    {
        let name = root.to_string();
        return quote!(Some(#name));
    }
    if let Some(field) = fields
        .iter()
        .find(|field| is_flatten(field) || (is_reference(field) && field.column.lateral.is_none()))
        && let Some(ident) = &field.ident
    {
        let value = ident.to_string();
        return quote! { Some(#value) };
    }

    quote! { None }
}

fn gen_references(
    fields: &[FieldMeta],
    crate_path: &proc_macro2::TokenStream,
) -> Vec<proc_macro2::TokenStream> {
    fields
        .iter()
        .filter(|field| is_reference(field))
        .filter_map(|field| {
            let ident = field.ident.as_ref()?;
            let logical_name = ident.to_string();
            let ty = option_inner_type(&field.ty).unwrap_or(&field.ty);
            if let Some(backref) = field.column.backref.as_ref() {
                let marker = &backref.path;
                return Some(quote! {
                    let backref = <#marker as #crate_path::Backref>::meta();
                    refs.push(#crate_path::ReferenceMeta {
                        logical_name: #logical_name,
                        table_name: backref.table_name,
                        table_schema: backref.table_schema,
                        columns: backref.columns,
                        join_type: backref.join_type,
                    });
                });
            }

            let reference = field.column.reference.as_ref()?;
            if !reference.is_join_reference() {
                return None;
            }
            if let Some(marker) = reference.relation.as_ref() {
                return Some(quote! {
                    let relation = <#marker as #crate_path::Backref>::meta();
                    refs.push(#crate_path::ReferenceMeta {
                        logical_name: #logical_name,
                        table_name: relation.table_name,
                        table_schema: relation.table_schema,
                        columns: relation.columns,
                        join_type: relation.join_type,
                    });
                });
            }
            let join_type = reference_join_type(reference, &field.ty, crate_path);
            let columns = reference_columns(reference, crate_path);

            Some(quote! {
                refs.push(#crate_path::ReferenceMeta {
                    logical_name: #logical_name,
                    table_name: <#ty as #crate_path::Record>::record_table_name(),
                    table_schema: <#ty as #crate_path::Record>::record_table_schema(),
                    columns: &[#(#columns),*],
                    join_type: #join_type,
                });
            })
        })
        .collect()
}

fn reference_join_type(
    reference: &crate::schemable::ReferenceSpec,
    ty: &Type,
    crate_path: &proc_macro2::TokenStream,
) -> proc_macro2::TokenStream {
    match reference.join.as_deref() {
        Some("left") => quote! { #crate_path::JoinType::Left },
        Some("inner") => quote! { #crate_path::JoinType::Inner },
        _ if is_option(ty) => quote! { #crate_path::JoinType::Left },
        _ => quote! { #crate_path::JoinType::Inner },
    }
}

fn reference_columns(
    reference: &crate::schemable::ReferenceSpec,
    crate_path: &proc_macro2::TokenStream,
) -> Vec<proc_macro2::TokenStream> {
    if !reference.on.is_empty() {
        return reference
            .on
            .iter()
            .map(|column| {
                let from = column.from.as_str();
                let to = column.to.as_str();
                quote! { #crate_path::JoinColumn { from: #from, to: #to } }
            })
            .collect();
    }
    let from = reference.from.as_deref().unwrap_or("");
    let to = reference.to.as_deref().unwrap_or("id");
    vec![quote! { #crate_path::JoinColumn { from: #from, to: #to } }]
}

/// Generate field initializers for unordered (name-based) struct construction.
fn gen_field_initializers_unordered(
    fields: &[FieldMeta],
    crate_path: &proc_macro2::TokenStream,
) -> Vec<proc_macro2::TokenStream> {
    let mut inits = Vec::with_capacity(fields.len());

    for field in fields {
        let Some(ident) = &field.ident else {
            continue;
        };

        let init = if is_skip(field) || !is_selectable(field) {
            gen_default_init(ident)
        } else if is_reference(field) {
            // Reference fields cannot be scanned unordered - they need prefixed column names
            gen_reference_unordered_error(ident, &field.ty, crate_path)
        } else if is_flatten(field) {
            gen_flatten_init_unordered(ident, &field.ty, crate_path)
        } else if is_json(field) {
            gen_json_init_unordered(ident, field, crate_path)
        } else {
            gen_scalar_init_unordered(ident, field)
        };

        inits.push(init);
    }

    inits
}

/// Generate default initialization for non-selectable field.
fn gen_default_init(ident: &syn::Ident) -> proc_macro2::TokenStream {
    quote! {
        #ident: ::core::default::Default::default(),
    }
}

/// Generate compile error for reference field in unordered scan.
fn gen_reference_unordered_error(
    ident: &syn::Ident,
    ty: &Type,
    crate_path: &proc_macro2::TokenStream,
) -> proc_macro2::TokenStream {
    let error_msg = format!(
        "Cannot use record_scan_unordered with reference field '{}' of type '{}'. \
        Reference fields require ordered scanning (record_scan_ordered) because they use \
        prefixed column names. Use record_scan_ordered or scan_row instead.",
        ident,
        quote::quote!(#ty)
    );
    quote! {
        #ident: {
            let unsupported: Result<#ty, #crate_path::sqlx::Error> =
                Err(#crate_path::sqlx::Error::ColumnNotFound(#error_msg.to_string()));
            unsupported?
        },
    }
}

/// Generate initialization for flattened field.
fn gen_flatten_init(
    ident: &syn::Ident,
    ty: &Type,
    crate_path: &proc_macro2::TokenStream,
) -> proc_macro2::TokenStream {
    quote! {
        #ident: <#ty as #crate_path::Record>::record_scan_ordered(row, start_idx)?,
    }
}

fn gen_optional_reference_init(
    ident: &syn::Ident,
    ty: &Type,
    crate_path: &proc_macro2::TokenStream,
) -> proc_macro2::TokenStream {
    let inner_ty = option_inner_type(ty).unwrap_or(ty);
    quote! {
        #ident: {
            let nested_cols = <#inner_ty as #crate_path::Record>::record_column_names();
            let start = *start_idx;
            let mut all_null = true;
            for offset in 0..nested_cols.len() {
                let raw = row.try_get_raw(start + offset)?;
                if !raw.is_null() {
                    all_null = false;
                    break;
                }
            }
            if all_null {
                *start_idx += nested_cols.len();
                None
            } else {
                Some(<#inner_ty as #crate_path::Record>::record_scan_ordered(row, start_idx)?)
            }
        },
    }
}

/// Generate initialization for JSON-deserialized field.
fn gen_json_init(
    ident: &syn::Ident,
    field: &FieldMeta,
    crate_path: &proc_macro2::TokenStream,
) -> proc_macro2::TokenStream {
    let decode = gen_json_decode(field, quote! { *start_idx }, crate_path);
    quote! {
        #ident: {
            let value = #decode;
            *start_idx += 1;
            value
        },
    }
}

/// Keeps nullability outside the JSON document in the SQLx storage type.
fn gen_json_storage(
    field: &FieldMeta,
    path: &proc_macro2::TokenStream,
) -> proc_macro2::TokenStream {
    if is_option(&field.ty) {
        quote! { ::core::option::Option<#path::serde_json::Value> }
    } else {
        quote! { #path::serde_json::Value }
    }
}

/// Encodes the same storage type for scalar binds and PostgreSQL arrays.
fn gen_json_encode(
    field: &FieldMeta,
    value: proc_macro2::TokenStream,
    path: &proc_macro2::TokenStream,
) -> (proc_macro2::TokenStream, proc_macro2::TokenStream) {
    let encode = if is_option(&field.ty) {
        quote! { #value.as_ref().map(#path::serde_json::to_value).transpose() }
    } else {
        quote! { #path::serde_json::to_value(&#value) }
    };
    let storage = gen_json_storage(field, path);
    (
        storage,
        quote! { #encode.map_err(|error| #path::sqlx::Error::Encode(Box::new(error))) },
    )
}

/// Reads SQL NULL before deserializing the inner JSON payload.
fn gen_json_decode(
    field: &FieldMeta,
    index: proc_macro2::TokenStream,
    path: &proc_macro2::TokenStream,
) -> proc_macro2::TokenStream {
    let storage = gen_json_storage(field, path);
    let decode = if is_option(&field.ty) {
        quote! { value.map(#path::serde_json::from_value).transpose() }
    } else {
        quote! { #path::serde_json::from_value(value) }
    };
    quote! {{
        let value: #storage = row.try_get(#index)?;
        #decode.map_err(|error| #path::sqlx::Error::Decode(Box::new(error)))?
    }}
}

/// Binds one JSON field through the same mapping for full and selected writes.
fn gen_bind_json(
    field: &FieldMeta,
    ident: &syn::Ident,
    path: &proc_macro2::TokenStream,
) -> proc_macro2::TokenStream {
    let (storage, encode) = gen_json_encode(field, quote! { self.#ident }, path);
    quote! {
        let value: #storage = #encode?;
        #path::sqlx::Arguments::add(args, value).map_err(#path::sqlx::Error::Encode)?;
    }
}

/// Generate initialization for scalar field.
fn gen_scalar_init(ident: &syn::Ident) -> proc_macro2::TokenStream {
    quote! {
        #ident: {
            let val = row.try_get(*start_idx)?;
            *start_idx += 1;
            val
        },
    }
}

/// Generate the record_column_names implementation.
fn gen_record_column_names(
    fields: &[FieldMeta],
    crate_path: &proc_macro2::TokenStream,
) -> Vec<proc_macro2::TokenStream> {
    let mut stmts = Vec::new();

    for field in fields {
        if is_skip(field) || !is_selectable(field) {
            continue;
        }

        if is_reference(field) {
            let ty = option_inner_type(&field.ty).unwrap_or(&field.ty);
            let field_name = field
                .column
                .name
                .as_ref()
                .map(|lit| lit.value())
                .or_else(|| field.ident.as_ref().map(|i| i.to_string()))
                .unwrap_or_default();

            stmts.push(quote! {
                {
                    let nested_cols = <#ty as #crate_path::Record>::record_column_names();
                    for col in nested_cols {
                        cols.push(format!("{}.{}", #field_name, col));
                    }
                }
            });
        } else if is_flatten(field) {
            let ty = &field.ty;
            stmts.push(quote! {
                cols.extend(<#ty as #crate_path::Record>::record_column_names());
            });
        } else {
            let col_name = field
                .column
                .name
                .as_ref()
                .map(|lit| lit.value())
                .or_else(|| field.ident.as_ref().map(|i| i.to_string()))
                .unwrap_or_default();
            stmts.push(quote! {
                cols.push(#col_name.to_string());
            });
        }
    }

    stmts
}

#[derive(Clone, Copy)]
enum BindMode {
    Insert,
    Update,
}

fn gen_write_column_names(
    fields: &[FieldMeta],
    crate_path: &proc_macro2::TokenStream,
    mode: BindMode,
    primary_keys: &[String],
) -> Vec<proc_macro2::TokenStream> {
    fields
        .iter()
        .filter(|field| bindable_for(field, mode, primary_keys, false))
        .filter_map(|field| {
            if is_flatten(field) {
                let ty = &field.ty;
                return Some(match mode {
                    BindMode::Insert => quote! {
                        cols.extend(<#ty as #crate_path::Record>::record_insert_column_names());
                    },
                    BindMode::Update => quote! {
                        cols.extend(<#ty as #crate_path::Record>::record_update_column_names());
                    },
                });
            }
            let col_name = field
                .column
                .name
                .as_ref()
                .map(|lit| lit.value())
                .or_else(|| field.ident.as_ref().map(|ident| ident.to_string()))?;
            Some(quote! {
                cols.push(#col_name.to_string());
            })
        })
        .collect()
}

fn gen_bind_statements(
    fields: &[FieldMeta],
    crate_path: &proc_macro2::TokenStream,
    mode: BindMode,
    primary_keys: &[String],
) -> Vec<proc_macro2::TokenStream> {
    fields
        .iter()
        .filter(|field| bindable_for(field, mode, primary_keys, false))
        .filter_map(|field| {
            let ident = field.ident.as_ref()?;
            if is_flatten(field) {
                let ty = &field.ty;
                return Some(match mode {
                    BindMode::Insert => quote! {
                        <#ty as #crate_path::Record>::record_bind_insert_values(&self.#ident, args)?;
                    },
                    BindMode::Update => quote! {
                        <#ty as #crate_path::Record>::record_bind_update_values(&self.#ident, args)?;
                    },
                });
            }
            if is_json(field) {
                let bind = gen_bind_json(field, ident, crate_path);
                return Some(quote! {{ #bind }});
            }
            Some(quote! {
                {
                    #crate_path::sqlx::Arguments::add(args, self.#ident.clone())
                        .map_err(#crate_path::sqlx::Error::Decode)?;
                }
            })
        })
        .collect()
}

fn gen_bind_selected_arms(
    fields: &[FieldMeta],
    crate_path: &proc_macro2::TokenStream,
    mode: BindMode,
    primary_keys: &[String],
) -> Vec<proc_macro2::TokenStream> {
    fields
        .iter()
        .filter(|field| bindable_for(field, mode, primary_keys, true))
        .filter_map(|field| {
            let ident = field.ident.as_ref()?;
            if is_flatten(field) {
                let ty = &field.ty;
                return Some(match mode {
                    BindMode::Insert => quote! {
                        nested if <#ty as #crate_path::Record>::record_insert_column_names()
                            .iter().any(|name| name == nested) => {
                            <#ty as #crate_path::Record>::record_bind_insert_selected(
                                &self.#ident, &[nested], args,
                            )?;
                        }
                    },
                    BindMode::Update => quote! {
                        nested if <#ty as #crate_path::Record>::record_update_column_names()
                            .iter().any(|name| name == nested) => {
                            <#ty as #crate_path::Record>::record_bind_update_selected(
                                &self.#ident, &[nested], args,
                            )?;
                        }
                    },
                });
            }
            let col_name = field
                .column
                .name
                .as_ref()
                .map(|lit| lit.value())
                .or_else(|| field.ident.as_ref().map(|ident| ident.to_string()))?;
            if is_json(field) {
                let bind = gen_bind_json(field, ident, crate_path);
                return Some(quote! {
                    #col_name => { #bind }
                });
            }
            Some(quote! {
                #col_name => {
                    #crate_path::sqlx::Arguments::add(args, self.#ident.clone())
                        .map_err(#crate_path::sqlx::Error::Decode)?;
                }
            })
        })
        .collect()
}

fn bindable_for(
    field: &FieldMeta,
    mode: BindMode,
    primary_keys: &[String],
    include_update_keys: bool,
) -> bool {
    match mode {
        BindMode::Insert => is_insertable(field),
        BindMode::Update => {
            is_updateable(field, primary_keys)
                || (include_update_keys
                    && is_write_candidate(field)
                    && is_primary_key(field, primary_keys))
        }
    }
}

/// Generate initialization for flattened field (unordered).
fn gen_flatten_init_unordered(
    ident: &syn::Ident,
    ty: &Type,
    crate_path: &proc_macro2::TokenStream,
) -> proc_macro2::TokenStream {
    quote! {
        #ident: <#ty as #crate_path::Record>::record_scan_unordered(row)?,
    }
}

/// Generate initialization for JSON-deserialized field (unordered).
fn gen_json_init_unordered(
    ident: &syn::Ident,
    field: &FieldMeta,
    crate_path: &proc_macro2::TokenStream,
) -> proc_macro2::TokenStream {
    let col_name = field
        .column
        .name
        .as_ref()
        .map(|lit| lit.value())
        .unwrap_or_else(|| ident.to_string());

    let decode = gen_json_decode(field, quote! { #col_name }, crate_path);
    quote! { #ident: #decode, }
}

/// Generate initialization for scalar field (unordered).
fn gen_scalar_init_unordered(ident: &syn::Ident, field: &FieldMeta) -> proc_macro2::TokenStream {
    let col_name = field
        .column
        .name
        .as_ref()
        .map(|lit| lit.value())
        .unwrap_or_else(|| ident.to_string());

    quote! {
        #ident: row.try_get(#col_name)?,
    }
}
