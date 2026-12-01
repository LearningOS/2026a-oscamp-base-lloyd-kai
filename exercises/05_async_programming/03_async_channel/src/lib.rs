//! # Async Channel
//!
//! In this exercise, you will use `tokio::sync::mpsc` async channels to implement producer-consumer pattern.
//!
//! ## Concepts
//! - `tokio::sync::mpsc::channel` creates bounded async channels
//! - Async `send` and `recv`
//! - Channel closing mechanism (receiver returns None after all senders are dropped)

use tokio::sync::mpsc;

/// Async producer-consumer:
/// - Create a producer task that sends each element from items sequentially
/// - Create a consumer task that receives all elements and collects them into Vec for return
///
/// Hint: Set channel capacity to items.len().max(1)
pub async fn producer_consumer(items: Vec<String>) -> Vec<String> {
    // Tokio 的有界通道要求非零容量。空输入仍由发送端关闭来通知消费者结束。
    let (sender, mut receiver) = mpsc::channel(items.len().max(1));
    let producer = tokio::spawn(async move {
        for item in items {
            sender.send(item).await.unwrap();
        }
    });
    let consumer = tokio::spawn(async move {
        let mut results = Vec::new();
        // 暂时没数据时挂起当前任务。发送端关闭且缓冲区读空后才返回 None。
        while let Some(item) = receiver.recv().await {
            results.push(item);
        }
        results
    });
    producer.await.unwrap();
    consumer.await.unwrap()
}

/// Fan‑in pattern: multiple producers, one consumer.
/// Create `n_producers` producers, each sending `"producer {id}: message"`.
/// Consumer collects all messages, sorts them, and returns.
pub async fn fan_in(n_producers: usize) -> Vec<String> {
    // 有界缓冲区满时，send.await 暂停相应生产者，让消费者先取走消息。
    let (sender, mut receiver) = mpsc::channel(n_producers.clamp(1, 16));
    let mut producers = Vec::with_capacity(n_producers);
    for id in 0..n_producers {
        let sender = sender.clone();
        producers.push(tokio::spawn(async move {
            sender.send(format!("producer {id}: message")).await.unwrap();
        }));
    }
    drop(sender); // 确保最后一个生产者离开时通道能关闭。
    let mut results = Vec::with_capacity(n_producers);
    while let Some(item) = receiver.recv().await {
        results.push(item);
    }
    for producer in producers {
        producer.await.unwrap();
    }
    results.sort_unstable(); // 生产者各自调度，返回值按题目要求统一排序。
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_producer_consumer() {
        let items = vec!["hello".into(), "async".into(), "world".into()];
        let result = producer_consumer(items.clone()).await;
        assert_eq!(result, items);
    }

    #[tokio::test]
    async fn test_producer_consumer_empty() {
        let result = producer_consumer(vec![]).await;
        assert!(result.is_empty());
    }

    #[tokio::test]
    async fn test_fan_in() {
        let result = fan_in(3).await;
        assert_eq!(
            result,
            vec![
                "producer 0: message",
                "producer 1: message",
                "producer 2: message",
            ]
        );
    }

    #[tokio::test]
    async fn test_fan_in_single() {
        let result = fan_in(1).await;
        assert_eq!(result, vec!["producer 0: message"]);
    }
}
