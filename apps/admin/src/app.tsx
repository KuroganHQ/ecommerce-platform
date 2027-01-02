import { LoadingState, showToast, ToastRegion } from "@platform/ui";
import { Navigate, Route, Router, type RouteSectionProps, useLocation } from "@solidjs/router";
import { QueryClientProvider } from "@tanstack/solid-query";
import { Match, onMount, Switch } from "solid-js";
import { lazyPage } from "./components/lazyPage.tsx";
import { ReauthDialog } from "./components/ReauthDialog.tsx";
import { Shell } from "./components/Shell.tsx";
import { onLocaleFailure, t } from "./i18n/index.ts";
import { queryClient } from "./lib/api.ts";
import { openAssistant } from "./lib/assistant.ts";
import { bootstrapSession, status } from "./lib/session.ts";
import { Login } from "./pages/Login.tsx";
import { ResetPassword } from "./pages/ResetPassword.tsx";
import { Signup } from "./pages/Signup.tsx";

const Home = lazyPage(() => import("./pages/Home.tsx"));
const Dashboard = lazyPage(() => import("./pages/Dashboard.tsx"));
const Products = lazyPage(() => import("./pages/Products.tsx"));
const Modules = lazyPage(() => import("./pages/Modules.tsx"));
const NewProduct = lazyPage(() => import("./pages/NewProduct.tsx"));
const ProductEditor = lazyPage(() => import("./pages/ProductEditor.tsx"));
const Categories = lazyPage(() => import("./pages/Categories.tsx"));
const Parameters = lazyPage(() => import("./pages/Parameters.tsx"));
const Domains = lazyPage(() => import("./pages/Domains.tsx"));
const Markets = lazyPage(() => import("./pages/Markets.tsx"));
const Staff = lazyPage(() => import("./pages/Staff.tsx"));
const StaffEmails = lazyPage(() => import("./pages/StaffEmails.tsx"));
const Billing = lazyPage(() => import("./pages/Billing.tsx"));
const AuditLog = lazyPage(() => import("./pages/AuditLog.tsx"));
const Security = lazyPage(() => import("./pages/Security.tsx"));
const PriceLists = lazyPage(() => import("./pages/PriceLists.tsx"));
const PriceListPrices = lazyPage(() => import("./pages/PriceListPrices.tsx"));
const Sales = lazyPage(() => import("./pages/Sales.tsx"));
const Coupons = lazyPage(() => import("./pages/Coupons.tsx"));
const Inventory = lazyPage(() => import("./pages/Inventory.tsx"));
const TaxProfile = lazyPage(() => import("./pages/TaxProfile.tsx"));
const ContentPages = lazyPage(() => import("./pages/ContentPages.tsx"));
const ContentEditor = lazyPage(() => import("./pages/ContentEditor.tsx"));
const ContentMenus = lazyPage(() => import("./pages/ContentMenus.tsx"));
const ContentLegal = lazyPage(() => import("./pages/ContentLegal.tsx"));
const Redirects = lazyPage(() => import("./pages/Redirects.tsx"));
const Imports = lazyPage(() => import("./pages/Imports.tsx"));
const DataImports = lazyPage(() => import("./pages/DataImports.tsx"));
const ArchivedOrders = lazyPage(() => import("./pages/ArchivedOrders.tsx"));
const DataPrivacy = lazyPage(() => import("./pages/DataPrivacy.tsx"));
const ExportFeeds = lazyPage(() => import("./pages/ExportFeeds.tsx"));
const SearchSynonyms = lazyPage(() => import("./pages/SearchSynonyms.tsx"));
const Collections = lazyPage(() => import("./pages/Collections.tsx"));
const Recommendations = lazyPage(() => import("./pages/Recommendations.tsx"));
const ShippingMethods = lazyPage(() => import("./pages/ShippingMethods.tsx"));
const CustomerSignIn = lazyPage(() => import("./pages/CustomerSignIn.tsx"));
const ShoppingAssistants = lazyPage(() => import("./pages/ShoppingAssistants.tsx"));
const PaymentMethods = lazyPage(() => import("./pages/PaymentMethods.tsx"));
const PaymentExceptions = lazyPage(() => import("./pages/PaymentExceptions.tsx"));
const BankTransactions = lazyPage(() => import("./pages/BankTransactions.tsx"));
const Orders = lazyPage(() => import("./pages/Orders.tsx"));
const NewOrder = lazyPage(() => import("./pages/NewOrder.tsx"));
const Withdrawals = lazyPage(() => import("./pages/Withdrawals.tsx"));
const OrderDetail = lazyPage(() => import("./pages/OrderDetail.tsx"));
const AiSettings = lazyPage(() => import("./pages/AiSettings.tsx"));
const Webhooks = lazyPage(() => import("./pages/Webhooks.tsx"));
const Developers = lazyPage(() => import("./pages/Developers.tsx"));
const Apps = lazyPage(() => import("./pages/Apps.tsx"));
const AppDetail = lazyPage(() => import("./pages/AppDetail.tsx"));
const AppEditor = lazyPage(() => import("./pages/AppEditor.tsx"));
const PlatformApps = lazyPage(() => import("./pages/PlatformApps.tsx"));
const AdTracking = lazyPage(() => import("./pages/AdTracking.tsx"));
const Ecomail = lazyPage(() => import("./pages/Ecomail.tsx"));
const Heureka = lazyPage(() => import("./pages/Heureka.tsx"));
const CheckoutOrigins = lazyPage(() => import("./pages/CheckoutOrigins.tsx"));
const PlatformJobs = lazyPage(() => import("./pages/PlatformJobs.tsx"));
const Subscribers = lazyPage(() => import("./pages/Subscribers.tsx"));
const Reviews = lazyPage(() => import("./pages/Reviews.tsx"));
const Flows = lazyPage(() => import("./pages/Flows.tsx"));
const FlowRun = lazyPage(() => import("./pages/FlowRun.tsx"));
const Segments = lazyPage(() => import("./pages/Segments.tsx"));
const Campaigns = lazyPage(() => import("./pages/Campaigns.tsx"));
const CampaignEditor = lazyPage(() => import("./pages/CampaignEditor.tsx"));
const Emails = lazyPage(() => import("./pages/Emails.tsx"));
const Brand = lazyPage(() => import("./pages/Brand.tsx"));
const EmailBranding = lazyPage(() => import("./pages/EmailBranding.tsx"));
const MoveShop = lazyPage(() => import("./pages/Move.tsx"));
const ShopStart = lazyPage(() => import("./pages/ShopStart.tsx"));
const Themes = lazyPage(() => import("./pages/Themes.tsx"));
const ThemeGithub = lazyPage(() => import("./pages/ThemeGithub.tsx"));
const ThemeChat = lazyPage(() => import("./pages/ThemeChat.tsx"));
const ThemeCode = lazyPage(() => import("./pages/ThemeCode.tsx"));
const Look = lazyPage(() => import("./pages/Look.tsx"));
const ContentPage = lazyPage(() => import("./pages/ContentPage.tsx"));
const NewPage = lazyPage(() => import("./pages/NewPage.tsx"));
const HomePage = lazyPage(() => import("./pages/HomePage.tsx"));
const Experiments = lazyPage(() => import("./pages/Experiments.tsx"));
const NewTest = lazyPage(() => import("./pages/NewTest.tsx"));
const Insights = lazyPage(() => import("./pages/Insights.tsx"));
const GoogleSearches = lazyPage(() => import("./pages/GoogleSearches.tsx"));
const Settings = lazyPage(() => import("./pages/Settings.tsx"));
const Customers = lazyPage(() => import("./pages/Customers.tsx"));
const CustomerDetail = lazyPage(() => import("./pages/CustomerDetail.tsx"));
const NotFound = lazyPage(() => import("./pages/NotFound.tsx"));

onLocaleFailure(() =>
  showToast({ title: t("errors.network"), tone: "error", closeLabel: t("common.close") }),
);

function Root(props: RouteSectionProps) {
  return (
    <>
      {props.children}
      <ReauthDialog />
      <ToastRegion label={t("app.notifications")} />
    </>
  );
}

/** Signed-in area: sends everyone else to the sign-in page, remembering where they were. */
function Protected(props: RouteSectionProps) {
  const location = useLocation();
  const next = () => encodeURIComponent(location.pathname + location.search);
  return (
    <Switch>
      <Match when={status() === "loading"}>
        <LoadingState label={t("common.loading")} />
      </Match>
      <Match when={status() === "signed-out"}>
        <Navigate href={`/login?next=${next()}`} />
      </Match>
      <Match when={status() === "signed-in"}>
        <Shell>{props.children}</Shell>
      </Match>
    </Switch>
  );
}

function BulkEditMoved() {
  onMount(openAssistant);
  return <Navigate href="/products" />;
}

export function App() {
  onMount(() => void bootstrapSession());
  return (
    <QueryClientProvider client={queryClient}>
      <Router root={Root}>
        <Route path="/login" component={Login} />
        <Route path="/reset-password" component={ResetPassword} />
        <Route path="/signup" component={Signup} />
        <Route path="/" component={Protected}>
          <Route path="/" component={Home} />
          <Route path="/start" component={ShopStart} />
          <Route path="/analytics" component={Dashboard} />
          <Route path="/insights" component={Insights} />
          <Route path="/insights/google" component={GoogleSearches} />
          <Route path="/products" component={Products} />
          <Route path="/products/new" component={NewProduct} />
          <Route path="/products/:id" component={ProductEditor} />
          <Route path="/categories" component={Categories} />
          <Route path="/parameters" component={Parameters} />
          <Route path="/inventory" component={Inventory} />
          <Route path="/ai/bulk-edit" component={BulkEditMoved} />
          <Route path="/price-lists" component={PriceLists} />
          <Route path="/price-lists/:id" component={PriceListPrices} />
          <Route path="/sales" component={Sales} />
          <Route path="/coupons" component={Coupons} />
          <Route path="/markets" component={Markets} />
          <Route path="/content/pages" component={ContentPages} />
          <Route path="/content/blog" component={ContentPages} />
          <Route path="/content/pages/new" component={NewPage} />
          <Route path="/content/pages/:id" component={ContentPage} />
          <Route path="/content/blog/new" component={ContentEditor} />
          <Route path="/content/blog/:id" component={ContentEditor} />
          <Route path="/content/menus" component={ContentMenus} />
          <Route path="/content/legal" component={ContentLegal} />
          <Route path="/content/redirects" component={Redirects} />
          <Route path="/themes" component={Themes} />
          <Route path="/themes/edit" component={ThemeChat} />
          <Route path="/themes/code" component={ThemeCode} />
          <Route path="/themes/look" component={Look} />
          <Route path={["/themes/github", "/themes/github/return"]} component={ThemeGithub} />
          <Route path="/home-page" component={HomePage} />
          <Route path="/experiments" component={Experiments} />
          <Route path="/experiments/new" component={NewTest} />
          <Route path="/experiments/new/:chain" component={NewTest} />
          <Route path="/experiments/:id" component={Experiments} />
          <Route path="/move" component={MoveShop} />
          <Route path="/imports" component={Imports} />
          <Route path="/imports/:id" component={Imports} />
          <Route path="/data/imports" component={DataImports} />
          <Route path="/data/imports/:id" component={DataImports} />
          <Route path="/data/archived-orders" component={ArchivedOrders} />
          <Route path="/data/privacy" component={DataPrivacy} />
          <Route path="/feeds" component={ExportFeeds} />
          <Route path="/settings" component={Settings} />
          <Route path="/settings/search" component={SearchSynonyms} />
          <Route path="/collections" component={Collections} />
          <Route path="/settings/recommendations" component={Recommendations} />
          <Route path="/settings/customer-sign-in" component={CustomerSignIn} />
          <Route path="/settings/shopping-assistants" component={ShoppingAssistants} />
          <Route path="/settings/ai" component={AiSettings} />
          <Route path="/orders" component={Orders} />
          <Route path="/orders/new" component={NewOrder} />
          <Route path="/customers" component={Customers} />
          <Route path="/customers/:id" component={CustomerDetail} />
          <Route path="/withdrawals" component={Withdrawals} />
          <Route path="/settings/modules" component={Modules} />
          <Route
            path="/settings/carriers"
            component={() => <Navigate href="/settings/modules" />}
          />
          <Route path="/orders/:id" component={OrderDetail} />
          <Route path="/payments/exceptions" component={PaymentExceptions} />
          <Route path="/payments/bank" component={BankTransactions} />
          <Route path="/settings/shipping" component={ShippingMethods} />
          <Route path="/settings/payments" component={PaymentMethods} />
          <Route path="/settings/tax" component={TaxProfile} />
          <Route path="/staff" component={Staff} />
          <Route path="/billing" component={Billing} />
          <Route path="/audit-log" component={AuditLog} />
          <Route path="/settings/webhooks" component={Webhooks} />
          <Route path="/settings/developers" component={Developers} />
          <Route path="/settings/developers/apps/:id" component={AppEditor} />
          <Route path="/apps" component={Apps} />
          <Route path="/apps/:slug" component={AppDetail} />
          <Route path="/settings/ad-tracking" component={AdTracking} />
          <Route path="/settings/ecomail" component={Ecomail} />
          <Route path="/settings/heureka" component={Heureka} />
          <Route path="/settings/domains" component={Domains} />
          <Route path="/settings/checkout-origins" component={CheckoutOrigins} />
          <Route path="/settings/emails" component={Emails} />
          <Route path="/settings/brand" component={Brand} />
          <Route path="/settings/email-branding" component={EmailBranding} />
          <Route path="/settings/staff-emails" component={StaffEmails} />
          <Route path="/marketing/subscribers" component={Subscribers} />
          <Route path="/marketing/reviews" component={Reviews} />
          <Route path="/marketing/flows" component={Flows} />
          <Route path="/marketing/flows/runs/:id" component={FlowRun} />
          <Route path="/marketing/segments" component={Segments} />
          <Route path="/marketing/campaigns" component={Campaigns} />
          <Route path="/marketing/campaigns/new" component={CampaignEditor} />
          <Route path="/marketing/campaigns/:id" component={CampaignEditor} />
          <Route path="/platform/jobs" component={PlatformJobs} />
          <Route path="/platform/apps" component={PlatformApps} />
          <Route path="/account/security" component={Security} />
          <Route path="*" component={NotFound} />
        </Route>
      </Router>
    </QueryClientProvider>
  );
}
