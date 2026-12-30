SELECT EXISTS(SELECT 1 FROM automation_wake_deliveries WHERE state = 'retired') AS has_retired_wake_deliveries
