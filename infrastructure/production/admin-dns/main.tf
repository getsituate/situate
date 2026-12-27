terraform {
  required_version = ">= 1.5.0, < 2.0.0"

  backend "local" {}

  required_providers {
    hcloud = {
      source  = "hetznercloud/hcloud"
      version = "1.72.0"
    }
  }
}

resource "hcloud_zone_rrset" "admin" {
  zone    = "getsituate.com"
  name    = "admin"
  type    = "CNAME"
  ttl     = 300
  records = [{ value = "getsituate.com." }]

  lifecycle {
    prevent_destroy = true
  }
}
