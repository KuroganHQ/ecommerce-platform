use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::tenancy::Role;

macro_rules! admin_pages {
    ($($page:ident $key:literal $path:literal $role:ident $about:literal,)+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
        #[schema(as = AiAdminPage)]
        pub enum AdminPage { $(#[serde(rename = $key)] $page),+ }

        impl AdminPage {
            pub const ALL: &'static [Self] = &[$(Self::$page),+];

            pub fn as_str(self) -> &'static str {
                match self { $(Self::$page => $key),+ }
            }

            pub fn path(self) -> &'static str {
                match self { $(Self::$page => $path),+ }
            }

            pub fn min_role(self) -> Role {
                match self { $(Self::$page => Role::$role),+ }
            }

            pub(super) fn about(self) -> &'static str {
                match self { $(Self::$page => $about),+ }
            }
        }
    };
}

admin_pages! {
    Home "home" "/" Staff "what waits for staff today (orders, payments, withdrawals, reviews) and the last 30 days",
    Dashboard "dashboard" "/analytics" Staff "sales, traffic and top products report",
    Insights "insights" "/insights" Staff "problems found in the shop's statistics",
    SearchConsole "search_console" "/insights/google" Staff "Google searches for which the shop's pages stand just below the first results, with a proposal for each page",
    Orders "orders" "/orders" Staff "all orders; open one to ship, cancel or refund it or to get its documents",
    Withdrawals "withdrawals" "/withdrawals" Staff "customers' withdrawals and returns",
    PaymentExceptions "payment_exceptions" "/payments/exceptions" Staff "late and duplicate payments to settle",
    BankTransactions "bank_transactions" "/payments/bank" Staff "bank transfers and matching them to orders",
    ArchivedOrders "archived_orders" "/data/archived-orders" Staff "orders imported from an older shop",
    Products "products" "/products" Staff "all products; open one to edit it",
    Categories "categories" "/categories" Staff "category tree and texts",
    Collections "collections" "/collections" Staff "hand-picked and automatic product collections",
    Inventory "inventory" "/inventory" Staff "stock levels and movements",
    Parameters "parameters" "/parameters" Staff "product parameters used in filters",
    Customers "customers" "/customers" Staff "customers and their orders",
    Segments "segments" "/marketing/segments" Staff "customer segments for campaigns",
    Subscribers "subscribers" "/marketing/subscribers" Staff "newsletter subscribers",
    Campaigns "campaigns" "/marketing/campaigns" Staff "email campaigns: write, schedule, send",
    Flows "flows" "/marketing/flows" Staff "automated emails such as abandoned cart",
    Reviews "reviews" "/marketing/reviews" Staff "product reviews to approve or answer",
    Sales "sales" "/sales" Staff "sale prices and scheduled sales",
    Coupons "coupons" "/coupons" Staff "discount codes",
    PriceLists "price_lists" "/price-lists" Staff "price lists per market and currency",
    Theme "theme" "/themes" Staff "the shop's design: its versions, layout and the AI theme editor",
    Look "look" "/themes/look" Staff "colours, fonts and rounded corners of the shop, with a live preview and earlier looks",
    ThemeCode "theme_code" "/themes/code" Admin "the files of the theme, for people who write code: edit, check, save as a new version",
    HomePage "home_page" "/home-page" Staff "the main banner of the shop's home page: texts, picture, preview and earlier versions",
    ContentPages "content_pages" "/content/pages" Staff "text pages of the shop",
    Blog "blog" "/content/blog" Staff "blog articles",
    Menus "menus" "/content/menus" Staff "header and footer menus",
    Redirects "redirects" "/content/redirects" Staff "redirects from old addresses",
    SearchSynonyms "search_synonyms" "/settings/search" Staff "search synonyms",
    Recommendations "recommendations" "/settings/recommendations" Staff "product recommendations",
    CustomerSignIn "customer_sign_in" "/settings/customer-sign-in" Staff "whether customers may sign in to their account with Google",
    ShoppingAssistants "shopping_assistants" "/settings/shopping-assistants" Staff "customers' AI assistants (MCP): switch them on or off, copy the address",
    Experiments "experiments" "/experiments" Admin "A/B tests",
    Brand "brand" "/settings/brand" Staff "the shop's name and logo, in the storefront, checkout and emails",
    Markets "markets" "/markets" Staff "countries, currencies and languages",
    Domains "domains" "/settings/domains" Staff "the shop's own domains: DNS records, state and the main address",
    CheckoutOrigins "checkout_origins" "/settings/checkout-origins" Admin "checkout domains",
    Legal "legal" "/content/legal" Staff "legal pages, seller details and the go-live check",
    PaymentMethods "payment_methods" "/settings/payments" Staff "payment methods",
    Tax "tax" "/settings/tax" Staff "VAT settings",
    ShippingMethods "shipping_methods" "/settings/shipping" Staff "shipping methods and their prices",
    Carriers "carriers" "/settings/modules" Staff "carriers and payment methods: which are on, set up and checked",
    Emails "emails" "/settings/emails" Admin "log of emails the shop sent, and addresses it never mails",
    EmailBranding "email_branding" "/settings/email-branding" Staff "texts of the emails customers get",
    StaffEmails "staff_emails" "/settings/staff-emails" Staff "who on the team is emailed about new orders and low stock, and the low-stock limit",
    Staff "staff" "/staff" Admin "staff members and their roles",
    Billing "billing" "/billing" Owner "the shop's own subscription to this platform: plan, status, card and invoices",
    AuditLog "audit_log" "/audit-log" Admin "who changed what",
    Privacy "privacy" "/data/privacy" Admin "data export and customer data erasure",
    Feeds "feeds" "/feeds" Staff "product feeds for Heureka, Google and others",
    AdTracking "ad_tracking" "/settings/ad-tracking" Admin "conversion tracking for ads",
    Ecomail "ecomail" "/settings/ecomail" Staff "newsletter contacts in step with Ecomail",
    Heureka "heureka" "/settings/heureka" Admin "Heureka review questionnaires (Ověřeno zákazníky, Overené zákazníkmi)",
    Webhooks "webhooks" "/settings/webhooks" Admin "webhooks for other systems",
    Apps "apps" "/apps" Staff "apps and integrations: what is installed and what can be added",
    Developers "developers" "/settings/developers" Admin "API keys with which other programs work with the shop, and the shop's own apps",
    ShopMove "shop_move" "/move" Admin "move a whole shop here from another platform",
    ShopImport "shop_import" "/imports" Admin "import from another shop",
    DataImport "data_import" "/data/imports" Admin "CSV import of products, customers and orders",
    AiSettings "ai_settings" "/settings/ai" Staff "AI usage, automatic AI texts and the glossary",
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_is_a_route_of_the_admin() {
        let routes = include_str!("../../../../../apps/admin/src/app.tsx");
        for page in AdminPage::ALL {
            let route = format!("<Route path=\"{}\"", page.path());
            assert!(routes.contains(&route), "{page:?}: no route {route}");
        }
    }
}
