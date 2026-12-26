CREATE INDEX purchases_customer_recent ON purchases (customer, checkout_started DESC NULLS LAST, id DESC);
