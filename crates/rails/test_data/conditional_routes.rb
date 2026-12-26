Rails.application.routes.draw do
  root to: "home#index"
  mount Letter::Engine, at: "/letters" if Rails.env.development?
  if Rails.env.production?
    get "a", to: "a#show"
  else
    get "b", to: "b#show"
  end
  scope module: "admin", as: "adm", path: "x" do
  end
end
